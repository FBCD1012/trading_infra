use super::*;

impl MicrostructureSamplePoint {
    pub(super) fn from_snapshot(snapshot: &LiquidityApiSnapshotV1) -> Self {
        let payload = &snapshot.snapshot;
        let monitor = payload
            .liquidity_map
            .monitor
            .as_ref()
            .or(payload.monitor.as_ref());
        let trade_flow = monitor.and_then(|monitor| monitor.trade_flow.as_ref());
        let vp_10m = monitor.and_then(|monitor| {
            monitor
                .volume_profiles
                .iter()
                .find(|profile| profile.window_secs == 600)
                .or_else(|| monitor.volume_profiles.first())
        });
        let cvd_trend = trade_flow
            .map(|flow| flow.cvd_trend)
            .unwrap_or(CvdTrend::Unavailable);
        let flow_state = trade_flow
            .map(|flow| flow.multi_window_flow_state)
            .unwrap_or(MultiWindowFlowState::Unavailable);
        let depth_pressure = monitor
            .map(|monitor| monitor.depth_pressure)
            .unwrap_or(DepthPressure::Unavailable);
        let execution_grade = payload.is_execution_grade && payload.latency.is_execution_grade;
        let data_confidence = format!("{:?}", payload.data_confidence);
        let missing_feeds = [
            ("depth", payload.latency.depth.is_none()),
            ("agg_trade", payload.latency.agg_trade.is_none()),
            ("book_ticker", payload.latency.book_ticker.is_none()),
        ]
        .into_iter()
        .filter_map(|(feed, missing)| missing.then_some(feed))
        .collect::<Vec<_>>();
        let missing_feeds = missing_feeds.join("|");
        let missing_reason = if !missing_feeds.is_empty() {
            format!("missing_feed:{missing_feeds}")
        } else if !execution_grade {
            "execution_latency_or_orderbook_age".to_string()
        } else {
            "none".to_string()
        };
        let emitted_time_ms = snapshot.generated_at.timestamp_millis();
        let engine_processed_time_ms = payload.market_clock.engine_processed_at.timestamp_millis();
        let age_ms = |received_at: Option<chrono::DateTime<Utc>>| {
            received_at.map(|value| (snapshot.generated_at - value).num_milliseconds().max(0))
        };
        let depth_update_id = payload
            .liquidity_map
            .orderbook_summary
            .as_ref()
            .map(|summary| summary.last_update_id);
        let vp_position = vp_10m
            .map(|profile| profile.current_position)
            .unwrap_or(VolumeProfilePosition::Unknown);
        let decision = classify_three_state(ThreeStateInput {
            flow_state,
            cvd_trend,
            depth_pressure,
            data_ready: !matches!(data_confidence.as_str(), "Low" | "Unavailable"),
            execution_grade,
            latency_ms: payload.latency.max_total_latency_ms,
            orderbook_age_ms: payload.latency.max_orderbook_age_ms,
            price_change_60s_bps: trade_flow.and_then(|flow| flow.price_change_60s_bps),
            price_change_300s_bps: trade_flow.and_then(|flow| flow_window_price_change(flow, 300)),
            price_change_600s_bps: trade_flow.and_then(|flow| flow_window_price_change(flow, 600)),
            vp_position,
        });
        Self {
            schema_version: MICROSTRUCTURE_SCHEMA_VERSION.to_string(),
            feature_version: MICROSTRUCTURE_FEATURE_VERSION.to_string(),
            ts_ms: snapshot.generated_at.timestamp_millis(),
            sample_time: snapshot.generated_at.to_rfc3339(),
            price: payload.liquidity_map.current_price,
            price_source: format!("{:?}", payload.liquidity_map.current_price_source),
            data_confidence,
            execution_grade,
            cvd_trend: format!("{:?}", cvd_trend),
            cvd_delta_10s: trade_flow.map(|flow| flow.cvd_delta_10s),
            cvd_delta_60s: trade_flow.map(|flow| flow.cvd_delta_60s),
            flow_state: format!("{:?}", flow_state),
            flow_decay_score: trade_flow.map(|flow| flow.flow_decay_score),
            price_change_10s_bps: trade_flow.and_then(|flow| flow.price_change_10s_bps),
            price_change_30s_bps: trade_flow.and_then(|flow| flow_window_price_change(flow, 30)),
            price_change_60s_bps: trade_flow.and_then(|flow| flow.price_change_60s_bps),
            price_change_180s_bps: trade_flow.and_then(|flow| flow_window_price_change(flow, 180)),
            price_change_300s_bps: trade_flow.and_then(|flow| flow_window_price_change(flow, 300)),
            price_change_600s_bps: trade_flow.and_then(|flow| flow_window_price_change(flow, 600)),
            depth_pressure: format!("{:?}", depth_pressure),
            exchange_event_time_ms: payload
                .market_clock
                .latest_exchange_event_time
                .map(|value| value.timestamp_millis()),
            transaction_time_ms: payload
                .market_clock
                .latest_transaction_time
                .map(|value| value.timestamp_millis()),
            received_time_ms: payload
                .market_clock
                .latest_local_received_at
                .map(|value| value.timestamp_millis()),
            engine_processed_time_ms,
            emitted_time_ms,
            depth_update_id,
            depth_age_ms: age_ms(
                payload
                    .latency
                    .depth
                    .as_ref()
                    .and_then(|value| value.local_received_at),
            ),
            agg_trade_age_ms: age_ms(
                payload
                    .latency
                    .agg_trade
                    .as_ref()
                    .and_then(|value| value.local_received_at),
            ),
            book_ticker_age_ms: age_ms(
                payload
                    .latency
                    .book_ticker
                    .as_ref()
                    .and_then(|value| value.local_received_at),
            ),
            missing_feeds,
            missing_reason,
            max_latency_ms: payload.latency.max_total_latency_ms,
            orderbook_age_ms: payload.latency.max_orderbook_age_ms,
            vp_10m_poc: vp_10m.and_then(|profile| profile.poc_price),
            vp_10m_position: format!("{:?}", vp_position),
            vp_10m_delta: vp_10m.map(|profile| profile.delta_volume),
            research_action: decision.action.as_str().to_string(),
            research_direction: decision.direction.as_str().to_string(),
            research_reason: decision.reason.as_str().to_string(),
            depth_behavior: payload.depth_behavior.clone(),
        }
    }
}

impl MicrostructureSampleRow {
    pub(super) fn from_point(
        point: &MicrostructureSamplePoint,
        cycle_ms: i64,
        run_id: &str,
        event_cluster_id: &str,
        sample_type: &str,
        event_tags: String,
    ) -> Self {
        let cycle_start_ms = (point.ts_ms / cycle_ms) * cycle_ms;
        let cycle_end_ms = cycle_start_ms + cycle_ms;
        let cycle_id = format_time_ms(cycle_start_ms);
        let sample_id = format!("{}:{}:{}", cycle_id, point.ts_ms, sample_type);
        Self {
            schema_version: point.schema_version.clone(),
            feature_version: point.feature_version.clone(),
            run_id: run_id.to_string(),
            observation_id: format!("{run_id}:{sample_id}"),
            event_cluster_id: event_cluster_id.to_string(),
            sample_id,
            cycle_id,
            cycle_start_time: format_time_ms(cycle_start_ms),
            cycle_end_time: format_time_ms(cycle_end_ms),
            sample_time: point.sample_time.clone(),
            sample_type: sample_type.to_string(),
            price: point.price,
            price_source: point.price_source.clone(),
            data_confidence: point.data_confidence.clone(),
            execution_grade: point.execution_grade,
            cvd_trend: point.cvd_trend.clone(),
            cvd_delta_10s: point.cvd_delta_10s,
            cvd_delta_60s: point.cvd_delta_60s,
            flow_state: point.flow_state.clone(),
            flow_decay_score: point.flow_decay_score,
            price_change_10s_bps: point.price_change_10s_bps,
            price_change_30s_bps: point.price_change_30s_bps,
            price_change_60s_bps: point.price_change_60s_bps,
            price_change_180s_bps: point.price_change_180s_bps,
            price_change_300s_bps: point.price_change_300s_bps,
            price_change_600s_bps: point.price_change_600s_bps,
            depth_pressure: point.depth_pressure.clone(),
            exchange_event_time_ms: point.exchange_event_time_ms,
            transaction_time_ms: point.transaction_time_ms,
            received_time_ms: point.received_time_ms,
            engine_processed_time_ms: point.engine_processed_time_ms,
            emitted_time_ms: point.emitted_time_ms,
            depth_update_id: point.depth_update_id,
            depth_age_ms: point.depth_age_ms,
            agg_trade_age_ms: point.agg_trade_age_ms,
            book_ticker_age_ms: point.book_ticker_age_ms,
            missing_feeds: point.missing_feeds.clone(),
            missing_reason: point.missing_reason.clone(),
            max_latency_ms: point.max_latency_ms,
            orderbook_age_ms: point.orderbook_age_ms,
            vp_10m_poc: point.vp_10m_poc,
            vp_10m_position: point.vp_10m_position.clone(),
            vp_10m_delta: point.vp_10m_delta,
            research_action: point.research_action.clone(),
            research_direction: point.research_direction.clone(),
            research_reason: point.research_reason.clone(),
            event_tags,
            depth_behavior: point.depth_behavior.clone(),
        }
    }
}

impl PendingMicrostructureMarkout {
    pub(super) fn from_sample_row(row: &MicrostructureSampleRow, sample_ts_ms: i64) -> Self {
        Self {
            schema_version: row.schema_version.clone(),
            feature_version: row.feature_version.clone(),
            run_id: row.run_id.clone(),
            observation_id: row.observation_id.clone(),
            event_cluster_id: row.event_cluster_id.clone(),
            sample_id: row.sample_id.clone(),
            sample_time: row.sample_time.clone(),
            sample_ts_ms,
            price: row.price,
            sample_type: row.sample_type.clone(),
            flow_state: row.flow_state.clone(),
            cvd_trend: row.cvd_trend.clone(),
            depth_pressure: row.depth_pressure.clone(),
            exchange_event_time_ms: row.exchange_event_time_ms,
            transaction_time_ms: row.transaction_time_ms,
            received_time_ms: row.received_time_ms,
            engine_processed_time_ms: Some(row.engine_processed_time_ms),
            emitted_time_ms: Some(row.emitted_time_ms),
            depth_update_id: row.depth_update_id,
            depth_age_ms: row.depth_age_ms,
            agg_trade_age_ms: row.agg_trade_age_ms,
            book_ticker_age_ms: row.book_ticker_age_ms,
            missing_feeds: row.missing_feeds.clone(),
            missing_reason: row.missing_reason.clone(),
            data_confidence: row.data_confidence.clone(),
            execution_grade: row.execution_grade,
            vp_10m_poc: row.vp_10m_poc,
            vp_10m_position: row.vp_10m_position.clone(),
            vp_10m_delta: row.vp_10m_delta,
            market_session: market_session(sample_ts_ms),
            volatility_60s_bps: row.price_change_60s_bps.map(f64::abs),
            sample_latency_ms: row.max_latency_ms,
            sample_orderbook_age_ms: row.orderbook_age_ms,
            research_action: row.research_action.clone(),
            research_direction: row.research_direction.clone(),
            research_reason: row.research_reason.clone(),
            next_horizon_index: 0,
        }
    }

    pub(crate) fn observation_id(&self) -> &str {
        &self.observation_id
    }

    pub(crate) const fn sample_ts_ms(&self) -> i64 {
        self.sample_ts_ms
    }
}

impl MicrostructureMarkoutRow {
    #[cfg(test)]
    pub(super) fn from_pending(
        pending: &PendingMicrostructureMarkout,
        point: &MicrostructureSamplePoint,
        horizon_sec: u64,
    ) -> Self {
        Self::from_pending_evidence(pending, point.price, point.ts_ms, horizon_sec)
    }

    pub(crate) fn from_pending_evidence(
        pending: &PendingMicrostructureMarkout,
        future_price: f64,
        actual_ts_ms: i64,
        horizon_sec: u64,
    ) -> Self {
        let raw_markout_bps = (future_price / pending.price - 1.0) * 10_000.0;
        let target_markout_ts_ms = pending.sample_ts_ms + (horizon_sec as i64) * 1_000;
        let signed_cvd_markout_bps = match pending.cvd_trend.as_str() {
            "Up" => Some(raw_markout_bps),
            "Down" => Some(-raw_markout_bps),
            _ => None,
        };
        Self {
            schema_version: pending.schema_version.clone(),
            feature_version: pending.feature_version.clone(),
            run_id: pending.run_id.clone(),
            observation_id: pending.observation_id.clone(),
            event_cluster_id: if pending.event_cluster_id.is_empty() {
                format!("{}:cluster:{}", pending.run_id, pending.sample_ts_ms)
            } else {
                pending.event_cluster_id.clone()
            },
            sample_id: pending.sample_id.clone(),
            sample_time: pending.sample_time.clone(),
            target_markout_time: format_time_ms(target_markout_ts_ms),
            actual_markout_time: Utc
                .timestamp_millis_opt(actual_ts_ms)
                .single()
                .map(|time| time.to_rfc3339())
                .unwrap_or_else(|| format_time_ms(actual_ts_ms)),
            markout_lag_ms: actual_ts_ms.saturating_sub(target_markout_ts_ms).max(0),
            horizon_sec,
            price: pending.price,
            future_price,
            raw_markout_bps,
            signed_cvd_markout_bps,
            reversal_markout_bps: signed_cvd_markout_bps.map(|value| -value),
            sample_type: pending.sample_type.clone(),
            flow_state: pending.flow_state.clone(),
            cvd_trend: pending.cvd_trend.clone(),
            depth_pressure: pending.depth_pressure.clone(),
            exchange_event_time_ms: pending.exchange_event_time_ms,
            transaction_time_ms: pending.transaction_time_ms,
            received_time_ms: pending.received_time_ms,
            engine_processed_time_ms: pending.engine_processed_time_ms,
            emitted_time_ms: pending.emitted_time_ms,
            depth_update_id: pending.depth_update_id,
            depth_age_ms: pending.depth_age_ms,
            agg_trade_age_ms: pending.agg_trade_age_ms,
            book_ticker_age_ms: pending.book_ticker_age_ms,
            missing_feeds: pending.missing_feeds.clone(),
            missing_reason: pending.missing_reason.clone(),
            data_confidence: pending.data_confidence.clone(),
            execution_grade: pending.execution_grade,
            vp_10m_poc: pending.vp_10m_poc,
            vp_10m_position: pending.vp_10m_position.clone(),
            vp_10m_delta: pending.vp_10m_delta,
            market_session: pending.market_session.clone(),
            volatility_60s_bps: pending.volatility_60s_bps,
            sample_latency_ms: pending.sample_latency_ms,
            sample_orderbook_age_ms: pending.sample_orderbook_age_ms,
            research_action: pending.research_action.clone(),
            research_direction: pending.research_direction.clone(),
            research_reason: pending.research_reason.clone(),
        }
    }

    pub(super) fn signal_role(&self) -> &'static str {
        if self.is_settlement_signal() {
            "SettlementSignal"
        } else {
            "PathSignal"
        }
    }

    pub(super) fn is_settlement_signal(&self) -> bool {
        self.horizon_sec == SETTLEMENT_HORIZON_SECS
    }
}

pub(super) fn sample_type_for_tags(tags: &[String]) -> &'static str {
    let has_flow = tags.iter().any(|tag| tag.starts_with("flow_state_changed"));
    let has_depth = tags
        .iter()
        .any(|tag| tag.starts_with("depth_pressure_changed"));
    match (has_flow, has_depth) {
        (true, false) => "flow_event",
        (false, true) => "depth_event",
        (true, true) => "microstructure_event",
        (false, false) => "event",
    }
}
