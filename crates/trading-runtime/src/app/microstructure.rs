use crate::{
    features::engine::enrich_market_regime_with_microstructure,
    liquidity::{
        domain::types::{CvdTrend, DepthPressure, MonitorSnapshot},
        service::contracts::LiquidityApiSnapshotV1,
    },
    types::{FeatureSnapshot, RealtimeMicrostructureSnapshot},
};

pub(super) fn enrich_features_with_realtime_microstructure(
    features: &mut FeatureSnapshot,
    snapshot: &LiquidityApiSnapshotV1,
) {
    features.microstructure = realtime_microstructure_from_liquidity(features, snapshot);
    enrich_market_regime_with_microstructure(
        &mut features.market_regime,
        features.microstructure.cvd_trend,
        features.microstructure.depth_pressure,
    );
}

pub(super) fn realtime_microstructure_from_liquidity(
    features: &FeatureSnapshot,
    snapshot: &LiquidityApiSnapshotV1,
) -> RealtimeMicrostructureSnapshot {
    let monitor = snapshot_monitor(snapshot);
    let trade_flow = monitor.and_then(|monitor| monitor.trade_flow.as_ref());
    let liquidation = monitor.and_then(|monitor| monitor.liquidation_flow.as_ref());
    let volume_profile = monitor.and_then(|monitor| {
        monitor
            .volume_profiles
            .iter()
            .find(|profile| profile.window_secs == 600)
            .or(monitor.tick_volume_profile.as_ref())
    });
    let cvd_trend = trade_flow
        .map(|flow| flow.cvd_trend)
        .filter(|trend| *trend != CvdTrend::Unavailable);
    let cvd_delta_60s = trade_flow.map(|flow| flow.cvd_delta_60s);
    let depth_pressure = monitor
        .map(|monitor| monitor.depth_pressure)
        .filter(|pressure| *pressure != DepthPressure::Unavailable);

    RealtimeMicrostructureSnapshot {
        ready: cvd_trend.is_some() && depth_pressure.is_some(),
        cvd_trend,
        cvd_delta_60s,
        depth_pressure,
        flow_state: trade_flow.map(|flow| flow.multi_window_flow_state),
        vp_10m_position: volume_profile.map(|profile| profile.current_position),
        price_change_60s_bps: trade_flow.and_then(|flow| flow.price_change_60s_bps),
        data_confidence: Some(snapshot.snapshot.data_confidence),
        execution_grade: snapshot.snapshot.is_execution_grade
            && snapshot.snapshot.latency.is_execution_grade,
        max_latency_ms: snapshot.snapshot.latency.max_event_age_ms(),
        orderbook_age_ms: snapshot
            .snapshot
            .latency
            .max_orderbook_age_ms
            .or_else(|| monitor.and_then(|monitor| monitor.orderbook_age_ms)),
        liquidation_net_10m_usdt: liquidation.map(|flow| flow.window_10m.net_long_minus_short_usdt),
        liquidation_long_10m_usdt: liquidation.map(|flow| flow.window_10m.long_liq_usdt),
        liquidation_short_10m_usdt: liquidation.map(|flow| flow.window_10m.short_liq_usdt),
        volume_profile_delta_10m: volume_profile.map(|profile| profile.delta_volume),
        price_cvd_divergence: realtime_price_cvd_divergence(features, cvd_trend, cvd_delta_60s),
        depth_support_per_min: depth_pressure.map(depth_support_sign),
        oi_change_bps_per_min: Some(features.oi_change_5m / 5.0).filter(|value| value.is_finite()),
        generated_at_ms: Some(snapshot.generated_at.timestamp_millis()),
    }
}

fn snapshot_monitor(snapshot: &LiquidityApiSnapshotV1) -> Option<&MonitorSnapshot> {
    snapshot
        .snapshot
        .monitor
        .as_ref()
        .or(snapshot.snapshot.liquidity_map.monitor.as_ref())
}

fn realtime_price_cvd_divergence(
    features: &FeatureSnapshot,
    cvd_trend: Option<CvdTrend>,
    cvd_delta_60s: Option<f64>,
) -> Option<f64> {
    let directional_cvd = match features.kline_structure.bias {
        crate::types::KlineStructureBias::Short => {
            cvd_trend == Some(CvdTrend::Down) || cvd_delta_60s.is_some_and(|delta| delta < 0.0)
        }
        crate::types::KlineStructureBias::Long => {
            cvd_trend == Some(CvdTrend::Up) || cvd_delta_60s.is_some_and(|delta| delta > 0.0)
        }
        crate::types::KlineStructureBias::Range => false,
    };
    if !directional_cvd {
        return Some(0.0);
    }
    let price_not_released = features.futures_ret_5m.abs() <= 0.0045
        && features
            .supertrend_1m
            .distance_bps
            .is_none_or(|distance| distance.abs() <= 80.0);
    Some(if price_not_released { 1.0 } else { 0.0 })
}

fn depth_support_sign(pressure: DepthPressure) -> f64 {
    match pressure {
        DepthPressure::BuyStrengthening => 1.0,
        DepthPressure::SellStrengthening => -1.0,
        DepthPressure::Mixed | DepthPressure::Unavailable => 0.0,
    }
}

#[cfg(test)]
mod tests {
    use chrono::Utc;

    use super::realtime_microstructure_from_liquidity;
    use crate::{
        liquidity::{
            domain::types::{
                CurrentPriceSource, CvdTrend, DataConfidence, DepthPressure,
                LiquidationFlowSummary, LiquidationWindowFlow, LiquidityMap, LiquidityStatus,
                MonitorSnapshot, MultiWindowFlowState, OrderBookStatus, PriceVolumeRelation,
                TickVolumeProfileSnapshot, TradeFlowSummary, TradeWindowFlow,
                VolumeProfilePosition,
            },
            service::contracts::{
                HighSignalDisplayMode, LiquidityApiSnapshotV1, LiquidityLatencySnapshot,
                LiquiditySnapshotPayloadV1, MarketClockSnapshot,
            },
        },
        types::{
            FeatureSnapshot, KlineStructureBias, KlineStructureSnapshot, MarketDirection,
            SupertrendSnapshot,
        },
    };

    #[test]
    fn derives_realtime_microstructure_from_liquidity_snapshot() {
        let mut features = FeatureSnapshot {
            futures_ret_5m: -0.001,
            oi_change_5m: 1.5,
            kline_structure: KlineStructureSnapshot {
                bias: KlineStructureBias::Short,
                ..KlineStructureSnapshot::default()
            },
            supertrend_1m: SupertrendSnapshot {
                direction: MarketDirection::Short,
                distance_bps: Some(24.0),
                ..SupertrendSnapshot::default()
            },
            ..FeatureSnapshot::default()
        };
        features.ts = 1_700_000_000_000;

        let snapshot = liquidity_snapshot();
        let micro = realtime_microstructure_from_liquidity(&features, &snapshot);

        assert!(micro.ready);
        assert_eq!(micro.cvd_trend, Some(CvdTrend::Down));
        assert_eq!(micro.cvd_delta_60s, Some(-42.0));
        assert_eq!(micro.depth_pressure, Some(DepthPressure::SellStrengthening));
        assert_eq!(micro.liquidation_net_10m_usdt, Some(900_000.0));
        assert_eq!(micro.volume_profile_delta_10m, Some(-320.0));
        assert_eq!(micro.price_cvd_divergence, Some(1.0));
        assert_eq!(micro.depth_support_per_min, Some(-1.0));
        assert_eq!(micro.oi_change_bps_per_min, Some(0.3));
        assert_eq!(
            micro.flow_state,
            Some(MultiWindowFlowState::EffectiveImpulse)
        );
        assert_eq!(
            micro.vp_10m_position,
            Some(VolumeProfilePosition::BelowValueArea)
        );
        assert_eq!(micro.price_change_60s_bps, Some(-5.0));
        assert_eq!(micro.data_confidence, Some(DataConfidence::High));
        assert!(micro.execution_grade);
        assert_eq!(micro.max_latency_ms, Some(120));
        assert_eq!(micro.orderbook_age_ms, Some(80));
    }

    fn liquidity_snapshot() -> LiquidityApiSnapshotV1 {
        let now = Utc::now();
        let monitor = MonitorSnapshot {
            data_confidence: DataConfidence::High,
            orderbook_age_ms: Some(80),
            trade_flow: Some(TradeFlowSummary {
                price_change_10s_bps: Some(-1.0),
                price_change_60s_bps: Some(-5.0),
                realized_volatility_60s_bps: None,
                realized_volatility_180s_bps: None,
                realized_volatility_600s_bps: None,
                realized_volatility: Default::default(),
                window_10s: TradeWindowFlow {
                    aggressive_buy_qty: 10.0,
                    aggressive_sell_qty: 20.0,
                    net_qty: -10.0,
                },
                window_60s: TradeWindowFlow {
                    aggressive_buy_qty: 40.0,
                    aggressive_sell_qty: 82.0,
                    net_qty: -42.0,
                },
                cvd_delta_10s: -10.0,
                cvd_delta_60s: -42.0,
                cvd_trend: CvdTrend::Down,
                price_volume_relation: PriceVolumeRelation::Divergent,
                flow_windows: Vec::new(),
                flow_decay_score: 0.0,
                multi_window_flow_state:
                    crate::liquidity::domain::types::MultiWindowFlowState::EffectiveImpulse,
            }),
            tick_volume_profile: Some(TickVolumeProfileSnapshot {
                ready: true,
                window_secs: 600,
                coverage_secs: 600,
                bucket_size: 25.0,
                trade_count: 1_000,
                total_volume: 1_000.0,
                buy_volume: 340.0,
                sell_volume: 660.0,
                delta_volume: -320.0,
                poc_price: Some(60_000.0),
                value_area_high: Some(60_200.0),
                value_area_low: Some(59_900.0),
                nearest_upper_hvn: None,
                nearest_lower_hvn: None,
                nearest_upper_lvn: None,
                nearest_lower_lvn: None,
                buy_poc_price: Some(60_050.0),
                sell_poc_price: Some(60_000.0),
                delta_poc_price: Some(60_000.0),
                current_position: VolumeProfilePosition::BelowValueArea,
            }),
            volume_profiles: Vec::new(),
            liquidation_flow: Some(LiquidationFlowSummary {
                window_1m: LiquidationWindowFlow {
                    long_liq_usdt: 100_000.0,
                    short_liq_usdt: 10_000.0,
                    net_long_minus_short_usdt: 90_000.0,
                    event_count: 2,
                },
                window_5m: LiquidationWindowFlow {
                    long_liq_usdt: 600_000.0,
                    short_liq_usdt: 50_000.0,
                    net_long_minus_short_usdt: 550_000.0,
                    event_count: 8,
                },
                window_10m: LiquidationWindowFlow {
                    long_liq_usdt: 1_000_000.0,
                    short_liq_usdt: 100_000.0,
                    net_long_minus_short_usdt: 900_000.0,
                    event_count: 12,
                },
                largest_liq_usdt_5m: 600_000.0,
                largest_liq_usdt_10m: 1_000_000.0,
                last_side: Some("SELL".to_string()),
                last_notional_usdt: Some(120_000.0),
                last_age_ms: Some(300),
            }),
            estimated_liquidation_map: None,
            retail_crowding: None,
            depth_bands: Vec::new(),
            depth_pressure: DepthPressure::SellStrengthening,
            wall_events: Vec::new(),
        };

        LiquidityApiSnapshotV1 {
            agg_trade_transport: None,
            schema_version: "1".to_string(),
            generated_at: now,
            symbol: "BTCUSDT".to_string(),
            refresh_ms: 500,
            snapshot: LiquiditySnapshotPayloadV1 {
                liquidity_map: LiquidityMap {
                    status: LiquidityStatus::Ready,
                    orderbook_status: OrderBookStatus::Ready,
                    current_price: 60_000.0,
                    current_price_source: CurrentPriceSource::AggTradeLast,
                    range_high: Some(60_200.0),
                    range_low: Some(59_800.0),
                    window_open: 60_100.0,
                    window_high: Some(60_180.0),
                    window_low: Some(59_950.0),
                    orderbook_summary: None,
                    above: Vec::new(),
                    below: Vec::new(),
                    structure_profiles: Vec::new(),
                    monitor: Some(monitor.clone()),
                },
                monitor: Some(monitor),
                high_signal: None,
                pinned_high_signal: None,
                high_signal_display_mode: HighSignalDisplayMode::None,
                orderbook_status: OrderBookStatus::Ready,
                data_confidence: DataConfidence::High,
                latency: LiquidityLatencySnapshot {
                    depth: None,
                    agg_trade: None,
                    book_ticker: None,
                    freshest: None,
                    max_total_latency_ms: Some(120),
                    max_orderbook_age_ms: Some(80),
                    is_execution_grade: true,
                },
                market_clock: MarketClockSnapshot {
                    latest_exchange_event_time: Some(now),
                    latest_transaction_time: Some(now),
                    latest_local_received_at: Some(now),
                    engine_processed_at: now,
                    emitted_at: now,
                },
                closed_kline_health: Default::default(),
                recent_agg_trades: Vec::new(),
                depth_behavior: None,
                depth_behavior_health: Default::default(),
                open_interest: crate::open_interest::OpenInterestSnapshotV1::default(),
                ten_minute_pricing: None,
                signal_age_ms: Some(0),
                is_execution_grade: true,
            },
        }
    }
}
