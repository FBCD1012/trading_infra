use serde::{Deserialize, Serialize};
use trading_infra::agg_trade_compact::AggTradeCompactSecondV1;
use trading_infra::depth_compact_contract::DepthCompactSecondV1;

pub const ABSORPTION_EPISODE_SCHEMA_V1: &str = "absorption_episode.v1";

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum AggressivePressureSide {
    Buy,
    Sell,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum PriceSide {
    Bid,
    Ask,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum AbsorptionEvidenceTier {
    ExactLocal,
    HistoricalProxy,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum AbsorptionStateV1 {
    AbsorptionPersistent,
    AbsorptionWithdrawing,
    PressureBreakthrough,
    Unconfirmed,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct SourceQualityV1 {
    pub depth_sequence_continuous: bool,
    pub trade_frontier_complete: bool,
    pub source_fresh: bool,
    pub late_source_rows: u64,
    pub dropped_source_rows: u64,
    pub flags: Vec<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct ImpactedDepthFactsV1 {
    pub impacted_side: PriceSide,
    pub add_qty: f64,
    pub cancel_qty: f64,
    pub execute_qty: f64,
    pub pulling_count: u64,
    pub refill_count: u64,
    pub add_then_cancel_qty: f64,
    pub cancel_then_refill_qty: f64,
    pub net_capacity_change_qty: f64,
    pub refill_minus_execution_qty: f64,
    pub refill_to_execution_ratio: Option<f64>,
    pub max_churn_score: f64,
    pub max_vacuum_score: f64,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct AbsorptionScaleFactsV1 {
    pub horizon_secs: u64,
    pub aggressive_buy_qty: f64,
    pub aggressive_sell_qty: f64,
    pub aggressive_buy_quote: f64,
    pub aggressive_sell_quote: f64,
    pub trade_count: u64,
    pub impacted_depth: Option<ImpactedDepthFactsV1>,
    pub aligned_displacement_bps: Option<f64>,
    pub path_length_bps: Option<f64>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct WallEvidenceV1 {
    pub wall_id: String,
    pub observed_at_ms: i64,
    pub current_state: String,
    pub current_notional_usdt: f64,
    pub refilled_quantity: f64,
    pub matched_trade_quantity: f64,
    pub estimated_cancelled_quantity: f64,
    pub sources_fresh: bool,
    pub depth_sequence_continuous: bool,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct AbsorptionEpisodeV1 {
    pub schema_version: String,
    pub episode_id: String,
    pub symbol: String,
    pub cutoff_ms: i64,
    pub pressure_side: AggressivePressureSide,
    pub impacted_side: PriceSide,
    pub evidence_tier: AbsorptionEvidenceTier,
    pub state: AbsorptionStateV1,
    pub scales: Vec<AbsorptionScaleFactsV1>,
    pub wall: Option<WallEvidenceV1>,
    pub quality: SourceQualityV1,
    pub rejection_reasons: Vec<String>,
    pub source_sha256: Vec<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct ExactDepthRollupV1 {
    pub cutoff_ms: i64,
    pub horizon_secs: u64,
    pub covered_seconds: u64,
    pub facts: ImpactedDepthFactsV1,
    pub late_source_rows: u64,
    pub dropped_source_rows: u64,
    pub admissible: bool,
    pub rejection_reasons: Vec<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct AggTradeFactV1 {
    pub aggregate_trade_id: Option<u64>,
    pub symbol: String,
    pub price: f64,
    pub quantity: f64,
    pub trade_time_ms: i64,
    pub exchange_event_time_ms: i64,
    pub local_received_at_ms: i64,
    pub is_buyer_maker: bool,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct AggTradeRollupV1 {
    pub cutoff_ms: i64,
    pub horizon_secs: u64,
    pub first_exchange_event_time_ms: i64,
    pub last_exchange_event_time_ms: i64,
    pub trade_count: u64,
    pub source_continuous: bool,
    pub aggressive_buy_qty: f64,
    pub aggressive_sell_qty: f64,
    pub aggressive_buy_quote: f64,
    pub aggressive_sell_quote: f64,
    pub net_pressure_quote: f64,
    pub pressure_side: AggressivePressureSide,
    pub displacement_bps: f64,
    pub aligned_displacement_bps: f64,
    pub path_length_bps: f64,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct WallLifecycleFactV1 {
    pub wall_id: String,
    pub observed_at_ms: i64,
    pub side: PriceSide,
    pub current_state: String,
    pub current_distance_bps: f64,
    pub current_notional_usdt: f64,
    pub refilled_quantity: f64,
    pub matched_trade_quantity: f64,
    pub estimated_cancelled_quantity: f64,
    pub sources_fresh: bool,
    pub depth_sequence_continuous: bool,
}

pub fn project_impacted_side(
    pressure_side: AggressivePressureSide,
    row: &DepthCompactSecondV1,
    minimum_execution_qty: f64,
) -> ImpactedDepthFactsV1 {
    let (
        impacted_side,
        add_qty,
        cancel_qty,
        execute_qty,
        pulling_count,
        refill_count,
        add_then_cancel_qty,
        cancel_then_refill_qty,
    ) = match pressure_side {
        AggressivePressureSide::Buy => (
            PriceSide::Ask,
            row.ask_add_qty,
            row.ask_cancel_qty,
            row.ask_execute_qty,
            row.ask_pulling_count,
            row.ask_refill_count,
            row.ask_add_then_cancel_qty,
            row.ask_cancel_then_refill_qty,
        ),
        AggressivePressureSide::Sell => (
            PriceSide::Bid,
            row.bid_add_qty,
            row.bid_cancel_qty,
            row.bid_execute_qty,
            row.bid_pulling_count,
            row.bid_refill_count,
            row.bid_add_then_cancel_qty,
            row.bid_cancel_then_refill_qty,
        ),
    };
    let refill_to_execution_ratio = (minimum_execution_qty.is_finite()
        && minimum_execution_qty >= 0.0
        && execute_qty >= minimum_execution_qty
        && execute_qty > 0.0)
        .then_some(add_qty / execute_qty)
        .filter(|value| value.is_finite());
    ImpactedDepthFactsV1 {
        impacted_side,
        add_qty,
        cancel_qty,
        execute_qty,
        pulling_count,
        refill_count,
        add_then_cancel_qty,
        cancel_then_refill_qty,
        net_capacity_change_qty: add_qty - cancel_qty - execute_qty,
        refill_minus_execution_qty: add_qty - execute_qty,
        refill_to_execution_ratio,
        max_churn_score: row.max_churn_score,
        max_vacuum_score: row.max_vacuum_score,
    }
}

pub fn rollup_exact_depth(
    pressure_side: AggressivePressureSide,
    rows: &[DepthCompactSecondV1],
    cutoff_ms: i64,
    horizon_secs: u64,
    minimum_execution_qty: f64,
) -> Option<ExactDepthRollupV1> {
    let horizon_ms = i64::try_from(horizon_secs).ok()?.checked_mul(1_000)?;
    let start_ms = cutoff_ms.checked_sub(horizon_ms)?;
    let selected = rows
        .iter()
        .filter(|row| row.bucket_start_ms >= start_ms && row.bucket_end_ms <= cutoff_ms)
        .collect::<Vec<_>>();
    if selected.is_empty() {
        return None;
    }

    let projected = selected
        .iter()
        .map(|row| project_impacted_side(pressure_side, row, minimum_execution_qty))
        .collect::<Vec<_>>();
    let impacted_side = projected[0].impacted_side;
    let add_qty = projected.iter().map(|row| row.add_qty).sum::<f64>();
    let cancel_qty = projected.iter().map(|row| row.cancel_qty).sum::<f64>();
    let execute_qty = projected.iter().map(|row| row.execute_qty).sum::<f64>();
    let ratio = (minimum_execution_qty.is_finite()
        && minimum_execution_qty >= 0.0
        && execute_qty >= minimum_execution_qty
        && execute_qty > 0.0)
        .then_some(add_qty / execute_qty)
        .filter(|value| value.is_finite());
    let late_source_rows = selected.iter().map(|row| row.late_source_row_count).sum();
    let dropped_source_rows = selected
        .iter()
        .map(|row| row.dropped_source_row_count)
        .sum();
    let mut rejection_reasons = Vec::new();
    if late_source_rows > 0 {
        rejection_reasons.push("DEPTH_LATE_SOURCE_ROWS".to_string());
    }
    if dropped_source_rows > 0 {
        rejection_reasons.push("DEPTH_DROPPED_SOURCE_ROWS".to_string());
    }
    for flag in selected.iter().flat_map(|row| &row.data_quality_flags) {
        let canonical = match flag.as_str() {
            "dropped_source_rows" => "DEPTH_DROPPED_SOURCE_ROWS",
            "late_source_rows" => "DEPTH_LATE_SOURCE_ROWS",
            other => other,
        };
        if !rejection_reasons.iter().any(|reason| reason == canonical) {
            rejection_reasons.push(canonical.to_string());
        }
    }
    Some(ExactDepthRollupV1 {
        cutoff_ms,
        horizon_secs,
        covered_seconds: selected.len() as u64,
        facts: ImpactedDepthFactsV1 {
            impacted_side,
            add_qty,
            cancel_qty,
            execute_qty,
            pulling_count: projected.iter().map(|row| row.pulling_count).sum(),
            refill_count: projected.iter().map(|row| row.refill_count).sum(),
            add_then_cancel_qty: projected.iter().map(|row| row.add_then_cancel_qty).sum(),
            cancel_then_refill_qty: projected.iter().map(|row| row.cancel_then_refill_qty).sum(),
            net_capacity_change_qty: add_qty - cancel_qty - execute_qty,
            refill_minus_execution_qty: add_qty - execute_qty,
            refill_to_execution_ratio: ratio,
            max_churn_score: projected
                .iter()
                .map(|row| row.max_churn_score)
                .fold(0.0, f64::max),
            max_vacuum_score: projected
                .iter()
                .map(|row| row.max_vacuum_score)
                .fold(0.0, f64::max),
        },
        late_source_rows,
        dropped_source_rows,
        admissible: rejection_reasons.is_empty(),
        rejection_reasons,
    })
}

pub fn rollup_aggressive_trades(
    rows: &[AggTradeFactV1],
    cutoff_ms: i64,
    horizon_secs: u64,
) -> Option<AggTradeRollupV1> {
    let horizon_ms = i64::try_from(horizon_secs).ok()?.checked_mul(1_000)?;
    let start_ms = cutoff_ms.checked_sub(horizon_ms)?;
    let mut selected = rows
        .iter()
        .filter(|row| {
            row.exchange_event_time_ms >= start_ms
                && row.exchange_event_time_ms <= cutoff_ms
                && row.price.is_finite()
                && row.price > 0.0
                && row.quantity.is_finite()
                && row.quantity > 0.0
        })
        .collect::<Vec<_>>();
    selected.sort_by_key(|row| (row.exchange_event_time_ms, row.aggregate_trade_id));
    let first = *selected.first()?;
    let last = *selected.last()?;
    let mut aggressive_buy_qty = 0.0;
    let mut aggressive_sell_qty = 0.0;
    let mut aggressive_buy_quote = 0.0;
    let mut aggressive_sell_quote = 0.0;
    let mut path_length_bps = 0.0;
    let mut previous_price: Option<f64> = None;
    for row in &selected {
        let quote = row.price * row.quantity;
        if row.is_buyer_maker {
            aggressive_sell_qty += row.quantity;
            aggressive_sell_quote += quote;
        } else {
            aggressive_buy_qty += row.quantity;
            aggressive_buy_quote += quote;
        }
        if let Some(previous) = previous_price {
            path_length_bps += ((row.price / previous) - 1.0_f64).abs() * 10_000.0;
        }
        previous_price = Some(row.price);
    }
    let net_pressure_quote = aggressive_buy_quote - aggressive_sell_quote;
    let pressure_side = if net_pressure_quote >= 0.0 {
        AggressivePressureSide::Buy
    } else {
        AggressivePressureSide::Sell
    };
    let displacement_bps = (last.price / first.price - 1.0) * 10_000.0;
    let aligned_displacement_bps = match pressure_side {
        AggressivePressureSide::Buy => displacement_bps,
        AggressivePressureSide::Sell => -displacement_bps,
    };
    Some(AggTradeRollupV1 {
        cutoff_ms,
        horizon_secs,
        first_exchange_event_time_ms: first.exchange_event_time_ms,
        last_exchange_event_time_ms: last.exchange_event_time_ms,
        trade_count: selected.len() as u64,
        source_continuous: selected.windows(2).all(|pair| {
            pair[0]
                .aggregate_trade_id
                .zip(pair[1].aggregate_trade_id)
                .is_some_and(|(left, right)| left.checked_add(1) == Some(right))
        }),
        aggressive_buy_qty,
        aggressive_sell_qty,
        aggressive_buy_quote,
        aggressive_sell_quote,
        net_pressure_quote,
        pressure_side,
        displacement_bps,
        aligned_displacement_bps,
        path_length_bps,
    })
}

pub fn rollup_compact_aggressive_trades(
    rows: &[AggTradeCompactSecondV1],
    cutoff_ms: i64,
    horizon_secs: u64,
) -> Option<AggTradeRollupV1> {
    let start_ms = cutoff_ms.checked_sub(i64::try_from(horizon_secs).ok()?.checked_mul(1_000)?)?;
    let selected = rows
        .iter()
        .filter(|row| row.bucket_start_ms >= start_ms && row.bucket_end_ms <= cutoff_ms)
        .collect::<Vec<_>>();
    let first = *selected.first()?;
    let last = *selected.last()?;
    let aggressive_buy_qty = selected.iter().map(|row| row.aggressive_buy_qty).sum();
    let aggressive_sell_qty = selected.iter().map(|row| row.aggressive_sell_qty).sum();
    let aggressive_buy_quote = selected.iter().map(|row| row.aggressive_buy_quote).sum();
    let aggressive_sell_quote = selected.iter().map(|row| row.aggressive_sell_quote).sum();
    let net_pressure_quote = aggressive_buy_quote - aggressive_sell_quote;
    let pressure_side = if net_pressure_quote >= 0.0 {
        AggressivePressureSide::Buy
    } else {
        AggressivePressureSide::Sell
    };
    let displacement_bps = (last.close_price / first.open_price - 1.0) * 10_000.0;
    let mut path_length_bps = selected.iter().map(|row| row.path_length_bps).sum::<f64>();
    path_length_bps += selected
        .windows(2)
        .map(|pair| ((pair[1].open_price / pair[0].close_price) - 1.0).abs() * 10_000.0)
        .sum::<f64>();
    Some(AggTradeRollupV1 {
        cutoff_ms,
        horizon_secs,
        first_exchange_event_time_ms: first.first_exchange_event_time_ms,
        last_exchange_event_time_ms: last.last_exchange_event_time_ms,
        trade_count: selected.iter().map(|row| row.trade_count).sum(),
        source_continuous: selected.iter().all(|row| row.aggregate_trade_id_continuous)
            && selected.windows(2).all(|pair| {
                pair[0]
                    .last_aggregate_trade_id
                    .zip(pair[1].first_aggregate_trade_id)
                    .is_some_and(|(left, right)| left.checked_add(1) == Some(right))
            }),
        aggressive_buy_qty,
        aggressive_sell_qty,
        aggressive_buy_quote,
        aggressive_sell_quote,
        net_pressure_quote,
        pressure_side,
        displacement_bps,
        aligned_displacement_bps: if pressure_side == AggressivePressureSide::Buy {
            displacement_bps
        } else {
            -displacement_bps
        },
        path_length_bps,
    })
}

pub fn select_causal_wall(
    rows: &[WallLifecycleFactV1],
    impacted_side: PriceSide,
    cutoff_ms: i64,
    maximum_age_ms: i64,
) -> Option<WallLifecycleFactV1> {
    if maximum_age_ms < 0 {
        return None;
    }
    rows.iter()
        .filter(|row| {
            row.side == impacted_side
                && row.observed_at_ms <= cutoff_ms
                && cutoff_ms.saturating_sub(row.observed_at_ms) <= maximum_age_ms
        })
        .max_by(|left, right| {
            left.observed_at_ms
                .cmp(&right.observed_at_ms)
                .then_with(|| {
                    right
                        .current_distance_bps
                        .total_cmp(&left.current_distance_bps)
                })
        })
        .cloned()
}

#[cfg(test)]
mod tests {
    use super::{AggressivePressureSide, ImpactedDepthFactsV1, PriceSide, project_impacted_side};
    use trading_infra::depth_compact_contract::DepthCompactSecondV1;

    fn second() -> DepthCompactSecondV1 {
        DepthCompactSecondV1 {
            schema_version: "depth_compact_second.v1".into(),
            symbol: "BTCUSDT".into(),
            bucket_start_ms: 1_000,
            bucket_end_ms: 2_000,
            last_exchange_event_time_ms: Some(1_900),
            last_received_time_ms: 1_920,
            input_row_count: 20,
            distinct_update_count: 4,
            bid_add_qty: 11.0,
            ask_add_qty: 22.0,
            bid_cancel_qty: 3.0,
            ask_cancel_qty: 4.0,
            bid_execute_qty: 5.0,
            ask_execute_qty: 8.0,
            bid_pulling_count: 2,
            ask_pulling_count: 3,
            bid_refill_count: 7,
            ask_refill_count: 9,
            bid_add_then_cancel_qty: 1.0,
            ask_add_then_cancel_qty: 2.0,
            bid_cancel_then_refill_qty: 6.0,
            ask_cancel_then_refill_qty: 10.0,
            cancel_to_execute_ratio: Some(0.5),
            cancel_asymmetry: Some(0.2),
            max_churn_score: 0.3,
            max_vacuum_score: 0.4,
            rapid_execution_count: 1,
            suspected_spoof_count: 0,
            late_source_row_count: 0,
            dropped_source_row_count: 0,
            data_quality_flags: Vec::new(),
        }
    }

    #[test]
    fn aggressive_buy_projects_to_ask_liquidity() {
        let projected = project_impacted_side(AggressivePressureSide::Buy, &second(), 0.1);
        assert_eq!(projected.impacted_side, PriceSide::Ask);
        assert_eq!(projected.add_qty, 22.0);
        assert_eq!(projected.cancel_qty, 4.0);
        assert_eq!(projected.execute_qty, 8.0);
        assert_eq!(projected.refill_count, 9);
        assert_eq!(projected.cancel_then_refill_qty, 10.0);
    }

    #[test]
    fn aggressive_sell_projects_to_bid_liquidity() {
        let projected = project_impacted_side(AggressivePressureSide::Sell, &second(), 0.1);
        assert_eq!(projected.impacted_side, PriceSide::Bid);
        assert_eq!(projected.add_qty, 11.0);
        assert_eq!(projected.cancel_qty, 3.0);
        assert_eq!(projected.execute_qty, 5.0);
        assert_eq!(projected.refill_count, 7);
        assert_eq!(projected.cancel_then_refill_qty, 6.0);
    }

    #[test]
    fn unsupported_execution_ratio_is_missing_and_all_primary_facts_are_finite() {
        let mut row = second();
        row.ask_execute_qty = 0.00001;
        let projected = project_impacted_side(AggressivePressureSide::Buy, &row, 0.1);
        assert_eq!(projected.refill_to_execution_ratio, None);
        assert!(projected.net_capacity_change_qty.is_finite());
        assert!(projected.refill_minus_execution_qty.is_finite());
    }

    #[test]
    fn supported_execution_ratio_is_finite() {
        let projected: ImpactedDepthFactsV1 =
            project_impacted_side(AggressivePressureSide::Buy, &second(), 0.1);
        assert_eq!(projected.refill_to_execution_ratio, Some(22.0 / 8.0));
        assert!(projected.refill_to_execution_ratio.unwrap().is_finite());
    }

    #[test]
    fn exact_rollup_uses_only_complete_seconds_at_or_before_cutoff() {
        let mut old = second();
        old.bucket_start_ms = 0;
        old.bucket_end_ms = 1_000;
        old.ask_add_qty = 100.0;
        let mut current = second();
        current.bucket_start_ms = 1_000;
        current.bucket_end_ms = 2_000;
        let mut future = second();
        future.bucket_start_ms = 2_000;
        future.bucket_end_ms = 3_000;
        future.ask_add_qty = 1_000.0;

        let rollup =
            super::rollup_exact_depth(AggressivePressureSide::Buy, &[old, current], 2_000, 1, 0.1)
                .unwrap();
        assert_eq!(rollup.covered_seconds, 1);
        assert_eq!(rollup.facts.add_qty, 22.0);
        assert!(
            super::rollup_exact_depth(AggressivePressureSide::Buy, &[future], 2_000, 1, 0.1,)
                .is_none()
        );
    }

    #[test]
    fn exact_rollup_surfaces_source_quality_failures() {
        let mut row = second();
        row.late_source_row_count = 2;
        row.dropped_source_row_count = 1;
        row.data_quality_flags = vec!["SOURCE_TIME_SPAN_EXCEEDED".into()];
        let rollup =
            super::rollup_exact_depth(AggressivePressureSide::Sell, &[row], 2_000, 1, 0.1).unwrap();
        assert!(!rollup.admissible);
        assert_eq!(rollup.late_source_rows, 2);
        assert_eq!(rollup.dropped_source_rows, 1);
        assert_eq!(
            rollup.rejection_reasons,
            vec![
                "DEPTH_LATE_SOURCE_ROWS",
                "DEPTH_DROPPED_SOURCE_ROWS",
                "SOURCE_TIME_SPAN_EXCEEDED"
            ]
        );
    }

    fn trade(
        time_ms: i64,
        price: f64,
        quantity: f64,
        is_buyer_maker: bool,
    ) -> super::AggTradeFactV1 {
        super::AggTradeFactV1 {
            aggregate_trade_id: Some(time_ms as u64),
            symbol: "BTCUSDT".into(),
            price,
            quantity,
            trade_time_ms: time_ms,
            exchange_event_time_ms: time_ms + 10,
            local_received_at_ms: time_ms + 20,
            is_buyer_maker,
        }
    }

    #[test]
    fn trade_rollup_is_causal_and_maps_aggressor_direction() {
        let rows = vec![
            trade(500, 99.0, 100.0, false),
            trade(1_100, 100.0, 2.0, false),
            trade(1_500, 101.0, 1.0, true),
            trade(2_100, 500.0, 100.0, false),
        ];
        let rollup = super::rollup_aggressive_trades(&rows, 2_000, 1).unwrap();
        assert_eq!(rollup.trade_count, 2);
        assert_eq!(rollup.aggressive_buy_qty, 2.0);
        assert_eq!(rollup.aggressive_sell_qty, 1.0);
        assert_eq!(rollup.pressure_side, AggressivePressureSide::Buy);
        assert!(rollup.aligned_displacement_bps > 0.0);
        assert!(rollup.path_length_bps > 0.0);
    }

    #[test]
    fn wall_selection_never_reads_after_cutoff_and_matches_impacted_side() {
        let walls = vec![
            super::WallLifecycleFactV1 {
                wall_id: "bid-old".into(),
                observed_at_ms: 1_700,
                side: PriceSide::Bid,
                current_state: "active".into(),
                current_distance_bps: 1.0,
                current_notional_usdt: 10.0,
                refilled_quantity: 1.0,
                matched_trade_quantity: 1.0,
                estimated_cancelled_quantity: 0.0,
                sources_fresh: true,
                depth_sequence_continuous: true,
            },
            super::WallLifecycleFactV1 {
                wall_id: "ask-causal".into(),
                observed_at_ms: 1_800,
                side: PriceSide::Ask,
                current_state: "active".into(),
                current_distance_bps: 2.0,
                current_notional_usdt: 20.0,
                refilled_quantity: 2.0,
                matched_trade_quantity: 1.0,
                estimated_cancelled_quantity: 0.0,
                sources_fresh: true,
                depth_sequence_continuous: true,
            },
            super::WallLifecycleFactV1 {
                wall_id: "ask-future".into(),
                observed_at_ms: 2_100,
                side: PriceSide::Ask,
                current_state: "active".into(),
                current_distance_bps: 0.5,
                current_notional_usdt: 100.0,
                refilled_quantity: 10.0,
                matched_trade_quantity: 10.0,
                estimated_cancelled_quantity: 0.0,
                sources_fresh: true,
                depth_sequence_continuous: true,
            },
        ];
        let selected = super::select_causal_wall(&walls, PriceSide::Ask, 2_000, 500).unwrap();
        assert_eq!(selected.wall_id, "ask-causal");
    }
}
