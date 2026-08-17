use super::*;

pub(super) fn append_microstructure_sample_csv(
    path: &Path,
    row: &MicrostructureSampleRow,
) -> anyhow::Result<()> {
    const HEADER: &str = "schema_version,feature_version,run_id,observation_id,event_cluster_id,sample_id,cycle_id,cycle_start_time,cycle_end_time,sample_time,sample_type,price,price_source,data_confidence,execution_grade,cvd_trend,cvd_delta_10s,cvd_delta_60s,flow_state,flow_decay_score,price_change_10s_bps,price_change_30s_bps,price_change_60s_bps,price_change_180s_bps,price_change_300s_bps,price_change_600s_bps,depth_pressure,exchange_event_time_ms,transaction_time_ms,received_time_ms,engine_processed_time_ms,emitted_time_ms,depth_update_id,depth_age_ms,agg_trade_age_ms,book_ticker_age_ms,missing_feeds,missing_reason,max_latency_ms,orderbook_age_ms,vp_10m_poc,vp_10m_position,vp_10m_delta,research_action,research_direction,research_reason,event_tags,depth_behavior_observed_at_ms,depth_behavior_window_secs,depth_behavior_row_count,bid_pulling_count,ask_pulling_count,bid_refill_count,ask_refill_count,execute_count,cancel_qty_est,add_qty,execute_qty_est,max_churn_score,max_vacuum_score,bid_add_then_cancel_qty,ask_add_then_cancel_qty,bid_cancel_then_refill_qty,ask_cancel_then_refill_qty,bid_add_then_cancel_share,ask_add_then_cancel_share,bid_cancel_then_refill_share,ask_cancel_then_refill_share,rapid_execution,suspected_spoof_liquidity";
    let depth = row.depth_behavior.as_ref();
    let fields = vec![
        row.schema_version.clone(),
        row.feature_version.clone(),
        row.run_id.clone(),
        row.observation_id.clone(),
        row.event_cluster_id.clone(),
        row.sample_id.clone(),
        row.cycle_id.clone(),
        row.cycle_start_time.clone(),
        row.cycle_end_time.clone(),
        row.sample_time.clone(),
        row.sample_type.clone(),
        format!("{:.2}", row.price),
        row.price_source.clone(),
        row.data_confidence.clone(),
        row.execution_grade.to_string(),
        row.cvd_trend.clone(),
        optional_f64(row.cvd_delta_10s),
        optional_f64(row.cvd_delta_60s),
        row.flow_state.clone(),
        optional_f64(row.flow_decay_score),
        optional_f64(row.price_change_10s_bps),
        optional_f64(row.price_change_30s_bps),
        optional_f64(row.price_change_60s_bps),
        optional_f64(row.price_change_180s_bps),
        optional_f64(row.price_change_300s_bps),
        optional_f64(row.price_change_600s_bps),
        row.depth_pressure.clone(),
        optional_i64(row.exchange_event_time_ms),
        optional_i64(row.transaction_time_ms),
        optional_i64(row.received_time_ms),
        row.engine_processed_time_ms.to_string(),
        row.emitted_time_ms.to_string(),
        row.depth_update_id
            .map(|value| value.to_string())
            .unwrap_or_default(),
        optional_i64(row.depth_age_ms),
        optional_i64(row.agg_trade_age_ms),
        optional_i64(row.book_ticker_age_ms),
        row.missing_feeds.clone(),
        row.missing_reason.clone(),
        optional_i64(row.max_latency_ms),
        optional_i64(row.orderbook_age_ms),
        optional_f64(row.vp_10m_poc),
        row.vp_10m_position.clone(),
        optional_f64(row.vp_10m_delta),
        row.research_action.clone(),
        row.research_direction.clone(),
        row.research_reason.clone(),
        row.event_tags.clone(),
        depth
            .map(|value| value.observed_at_ms.to_string())
            .unwrap_or_default(),
        depth
            .map(|value| value.source_window_secs.to_string())
            .unwrap_or_default(),
        depth
            .map(|value| value.row_count.to_string())
            .unwrap_or_default(),
        depth
            .map(|value| value.bid_pulling_count.to_string())
            .unwrap_or_default(),
        depth
            .map(|value| value.ask_pulling_count.to_string())
            .unwrap_or_default(),
        depth
            .map(|value| value.bid_refill_count.to_string())
            .unwrap_or_default(),
        depth
            .map(|value| value.ask_refill_count.to_string())
            .unwrap_or_default(),
        depth
            .map(|value| value.execute_count.to_string())
            .unwrap_or_default(),
        depth
            .map(|value| value.cancel_qty_est.to_string())
            .unwrap_or_default(),
        depth
            .map(|value| value.add_qty.to_string())
            .unwrap_or_default(),
        depth
            .map(|value| value.execute_qty_est.to_string())
            .unwrap_or_default(),
        depth
            .map(|value| value.max_churn_score.to_string())
            .unwrap_or_default(),
        depth
            .map(|value| value.max_vacuum_score.to_string())
            .unwrap_or_default(),
        depth
            .map(|value| value.bid_add_then_cancel_qty.to_string())
            .unwrap_or_default(),
        depth
            .map(|value| value.ask_add_then_cancel_qty.to_string())
            .unwrap_or_default(),
        depth
            .map(|value| value.bid_cancel_then_refill_qty.to_string())
            .unwrap_or_default(),
        depth
            .map(|value| value.ask_cancel_then_refill_qty.to_string())
            .unwrap_or_default(),
        depth
            .map(|value| value.bid_add_then_cancel_share.to_string())
            .unwrap_or_default(),
        depth
            .map(|value| value.ask_add_then_cancel_share.to_string())
            .unwrap_or_default(),
        depth
            .map(|value| value.bid_cancel_then_refill_share.to_string())
            .unwrap_or_default(),
        depth
            .map(|value| value.ask_cancel_then_refill_share.to_string())
            .unwrap_or_default(),
        depth
            .map(|value| value.rapid_execution.to_string())
            .unwrap_or_default(),
        depth
            .map(|value| value.suspected_spoof_liquidity.to_string())
            .unwrap_or_default(),
    ];
    append_csv_row(
        path,
        HEADER,
        &fields,
        CsvHeaderPolicy::RotateDotLegacyOnMismatch,
    )
}

#[cfg(test)]
pub(super) fn append_microstructure_markout_csv(
    path: &Path,
    row: &MicrostructureMarkoutRow,
) -> anyhow::Result<()> {
    append_csv_row(
        path,
        MICROSTRUCTURE_MARKOUT_HEADER,
        &microstructure_markout_fields(row),
        CsvHeaderPolicy::RotateDotLegacyOnMismatch,
    )
}

pub(in crate::app) const MICROSTRUCTURE_MARKOUT_HEADER: &str = "schema_version,feature_version,run_id,observation_id,event_cluster_id,sample_id,sample_time,target_markout_time,actual_markout_time,markout_lag_ms,horizon_sec,signal_role,is_settlement_signal,settlement_horizon_sec,price,future_price,raw_markout_bps,signed_cvd_markout_bps,reversal_markout_bps,sample_type,flow_state,cvd_trend,depth_pressure,exchange_event_time_ms,transaction_time_ms,received_time_ms,engine_processed_time_ms,emitted_time_ms,depth_update_id,depth_age_ms,agg_trade_age_ms,book_ticker_age_ms,missing_feeds,missing_reason,data_confidence,execution_grade,vp_10m_poc,vp_10m_position,vp_10m_delta,market_session,volatility_60s_bps,sample_latency_ms,sample_orderbook_age_ms,research_action,research_direction,research_reason";

pub(in crate::app) fn microstructure_markout_fields(row: &MicrostructureMarkoutRow) -> Vec<String> {
    vec![
        row.schema_version.clone(),
        row.feature_version.clone(),
        row.run_id.clone(),
        row.observation_id.clone(),
        row.event_cluster_id.clone(),
        row.sample_id.clone(),
        row.sample_time.clone(),
        row.target_markout_time.clone(),
        row.actual_markout_time.clone(),
        row.markout_lag_ms.to_string(),
        row.horizon_sec.to_string(),
        row.signal_role().to_string(),
        row.is_settlement_signal().to_string(),
        SETTLEMENT_HORIZON_SECS.to_string(),
        format!("{:.2}", row.price),
        format!("{:.2}", row.future_price),
        format!("{:.4}", row.raw_markout_bps),
        optional_f64(row.signed_cvd_markout_bps),
        optional_f64(row.reversal_markout_bps),
        row.sample_type.clone(),
        row.flow_state.clone(),
        row.cvd_trend.clone(),
        row.depth_pressure.clone(),
        optional_i64(row.exchange_event_time_ms),
        optional_i64(row.transaction_time_ms),
        optional_i64(row.received_time_ms),
        row.engine_processed_time_ms
            .map(|value| value.to_string())
            .unwrap_or_default(),
        row.emitted_time_ms
            .map(|value| value.to_string())
            .unwrap_or_default(),
        row.depth_update_id
            .map(|value| value.to_string())
            .unwrap_or_default(),
        optional_i64(row.depth_age_ms),
        optional_i64(row.agg_trade_age_ms),
        optional_i64(row.book_ticker_age_ms),
        row.missing_feeds.clone(),
        row.missing_reason.clone(),
        row.data_confidence.clone(),
        row.execution_grade.to_string(),
        optional_f64(row.vp_10m_poc),
        row.vp_10m_position.clone(),
        optional_f64(row.vp_10m_delta),
        row.market_session.clone(),
        optional_f64(row.volatility_60s_bps),
        optional_i64(row.sample_latency_ms),
        optional_i64(row.sample_orderbook_age_ms),
        row.research_action.clone(),
        row.research_direction.clone(),
        row.research_reason.clone(),
    ]
}
