use std::path::{Path, PathBuf};

use anyhow::{Context, ensure};
use tokio::time::{Duration, interval};

use super::{
    microstructure_samples::MicrostructureSampleCollector,
    microstructure_settlement::MicrostructureSettlementAdapter,
    ten_minute_pricing::TenMinutePricingCollector,
    ten_minute_pricing_settlement::TenMinutePricingSettlementAdapter,
};
use crate::{
    alpha::{
        TenMinuteCrossMarketFeaturesV1, TenMinutePricingContextV1, project_order_book_features,
    },
    config::Config,
    settlement::{
        AdapterRegistry, SettlementDispatcher, SettlementKernel, SettlementTrade,
        SqliteSettlementStore,
    },
    strategy::liquidity_link::StrategyLiquidityLink,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TenMinutePricingSourceUpdate {
    pub generated_at_ms: i64,
    pub pricing_sample_id: Option<String>,
    pub pricing_ready: bool,
    pub blockers: Vec<String>,
}

struct TenMinutePricingSourceRuntime {
    pricing: TenMinutePricingCollector,
    microstructure: MicrostructureSampleCollector,
    kernel: SettlementKernel,
    dispatcher: SettlementDispatcher,
    maintenance_store: SqliteSettlementStore,
    settlement_retention_ms: i64,
    settlement_maintenance_interval_ms: i64,
    settlement_cleanup_batch_size: u64,
    last_settlement_maintenance_ms: Option<i64>,
    last_snapshot_ms: Option<i64>,
}

impl TenMinutePricingSourceRuntime {
    fn new(config: &Config, database_path: &Path) -> anyhow::Result<Self> {
        let kernel = SettlementKernel::new(SqliteSettlementStore::open(
            database_path,
            config.settlement.busy_timeout_ms,
        )?);
        let mut registry = AdapterRegistry::new();
        registry.register(Box::new(TenMinutePricingSettlementAdapter::new(
            config.ten_minute_pricing.markouts_path.clone().into(),
        )))?;
        registry.register(Box::new(MicrostructureSettlementAdapter::new(config)))?;
        let dispatcher = SettlementDispatcher::new(
            SqliteSettlementStore::open(database_path, config.settlement.busy_timeout_ms)?,
            registry,
            config.settlement.delivery_retry_base_ms,
            config.settlement.delivery_retry_max_ms,
        );
        let settlement_retention_ms =
            i64::try_from(config.ten_minute_pricing.source_settlement_retention_hours)
                .context("pricing source settlement retention is too large")?
                .checked_mul(3_600_000)
                .context("pricing source settlement retention overflow")?;
        let settlement_maintenance_interval_ms = i64::try_from(
            config
                .ten_minute_pricing
                .source_settlement_maintenance_interval_secs,
        )
        .context("pricing source settlement maintenance interval is too large")?
        .checked_mul(1_000)
        .context("pricing source settlement maintenance interval overflow")?;
        Ok(Self {
            pricing: TenMinutePricingCollector::new(config),
            microstructure: MicrostructureSampleCollector::new_with_storage_maintenance(
                config, None,
            ),
            kernel,
            dispatcher,
            maintenance_store: SqliteSettlementStore::open(
                database_path,
                config.settlement.busy_timeout_ms,
            )?,
            settlement_retention_ms,
            settlement_maintenance_interval_ms,
            settlement_cleanup_batch_size: config
                .ten_minute_pricing
                .source_settlement_cleanup_batch_size,
            last_settlement_maintenance_ms: None,
            last_snapshot_ms: None,
        })
    }

    fn maintain_settlement_storage(&mut self, now_ms: i64) -> anyhow::Result<()> {
        if self.last_settlement_maintenance_ms.is_some_and(|last| {
            now_ms.saturating_sub(last) < self.settlement_maintenance_interval_ms
        }) {
            return Ok(());
        }
        self.last_settlement_maintenance_ms = Some(now_ms);
        let cutoff_ms = now_ms.saturating_sub(self.settlement_retention_ms).max(0);
        let cleanup = self
            .maintenance_store
            .cleanup_acknowledged_before(cutoff_ms, self.settlement_cleanup_batch_size)?;
        ensure!(
            !cleanup.skipped_missing_indexes,
            "pricing source settlement retention indexes are missing"
        );
        Ok(())
    }

    fn observe_snapshot(
        &mut self,
        snapshot: &crate::liquidity::service::contracts::LiquidityApiSnapshotV1,
    ) -> anyhow::Result<TenMinutePricingSourceUpdate> {
        let generated_at_ms = snapshot.generated_at.timestamp_millis();
        ensure!(generated_at_ms > 0, "liquidity snapshot time is invalid");
        if self
            .last_snapshot_ms
            .is_some_and(|previous| generated_at_ms <= previous)
        {
            return Ok(TenMinutePricingSourceUpdate {
                generated_at_ms,
                pricing_sample_id: None,
                pricing_ready: false,
                blockers: vec!["duplicate_or_out_of_order_snapshot".into()],
            });
        }
        self.last_snapshot_ms = Some(generated_at_ms);

        let trades = snapshot
            .snapshot
            .recent_agg_trades
            .iter()
            .filter_map(|trade| {
                Some(SettlementTrade {
                    aggregate_trade_id: i64::try_from(trade.aggregate_trade_id?).ok()?,
                    event_ts_ms: trade.ts.timestamp_millis(),
                    price: trade.price,
                    source: "AggTradeLast".into(),
                    aggressive_buy: Some(trade.aggressive_buy),
                })
            })
            .collect::<Vec<_>>();
        self.kernel.observe_trades(trades)?;
        self.dispatcher.dispatch_due(generated_at_ms)?;
        self.maintain_settlement_storage(generated_at_ms)?;
        self.microstructure
            .observe_snapshot_with_kernel(snapshot, &mut self.kernel);

        let Some(base) = snapshot.snapshot.ten_minute_pricing.clone() else {
            return Ok(TenMinutePricingSourceUpdate {
                generated_at_ms,
                pricing_sample_id: None,
                pricing_ready: false,
                blockers: vec!["ten_minute_liquidity_facts_unavailable".into()],
            });
        };
        let context = TenMinutePricingContextV1 {
            schema_version: "ten_minute_pricing_context.v1".into(),
            generated_at_ms,
            base,
            order_book: project_order_book_features(snapshot),
            cross_market: TenMinuteCrossMarketFeaturesV1::default(),
        };
        let mut blockers = context.base.blockers.clone();
        blockers.extend(context.order_book.blockers.clone());
        blockers.sort();
        blockers.dedup();
        let pricing_ready =
            context.base.ready && context.order_book.ready && context.order_book.execution_grade;
        let pricing_sample_id = if self
            .pricing
            .should_sample(context.base.window_start_ms, context.generated_at_ms)
        {
            self.pricing
                .observe_context_with_kernel(context, &mut self.kernel)?
        } else {
            None
        };
        Ok(TenMinutePricingSourceUpdate {
            generated_at_ms,
            pricing_sample_id,
            pricing_ready,
            blockers,
        })
    }
}

pub async fn run_ten_minute_pricing_source(
    config: Config,
    liquidity_url: String,
    database_path: PathBuf,
    interval_ms: u64,
    stale_after_ms: i64,
    once: bool,
) -> anyhow::Result<()> {
    ensure!(interval_ms > 0, "pricing source interval must be positive");
    ensure!(
        stale_after_ms > 0,
        "pricing source stale limit must be positive"
    );
    let link = StrategyLiquidityLink::http(liquidity_url);
    let mut runtime = TenMinutePricingSourceRuntime::new(&config, &database_path)?;
    let mut ticks = interval(Duration::from_millis(interval_ms));
    println!("[启动] 十分钟定价事实记录器 · RESEARCH ONLY · NO TRADE");
    loop {
        ticks.tick().await;
        match link.latest_snapshot().await {
            Ok(Some(snapshot)) => {
                let now_ms = chrono::Utc::now().timestamp_millis();
                let age_ms = now_ms.saturating_sub(snapshot.generated_at.timestamp_millis());
                if age_ms > stale_after_ms {
                    println!(
                        "[等待] Liquidity 快照陈旧 · age={}ms · limit={}ms · 未写样本",
                        age_ms, stale_after_ms
                    );
                } else {
                    let update = runtime
                        .observe_snapshot(&snapshot)
                        .context("failed to record ten-minute pricing snapshot")?;
                    if let Some(sample_id) = update.pricing_sample_id {
                        println!("[样本] {sample_id} · 已写入 · 等待十分钟结算");
                    } else if !update.pricing_ready {
                        println!("[等待] {}", update.blockers.join(" | "));
                    }
                }
            }
            Ok(None) => println!("[等待] Liquidity 快照不可用 · 未写样本"),
            Err(error) => println!("[等待] Liquidity 请求失败 · {error:#}"),
        }
        if once {
            return Ok(());
        }
    }
}

#[cfg(test)]
mod tests {
    use chrono::{TimeZone, Utc};
    use trading_core::{
        liquidity_domain::{
            CurrentPriceSource, CvdTrend, DataConfidence, DepthPressure, LiquidityMap,
            LiquidityStatus, MonitorSnapshot, MultiWindowFlowState, OrderBookStatus,
            OrderBookSummary, PriceVolumeRelation, TradeFlowSummary, TradeWindowFlow,
        },
        liquidity_service::{
            AggTradeSnapshot, HighSignalDisplayMode, LiquidityApiSnapshotV1,
            LiquidityLatencySnapshot, LiquiditySnapshotPayloadV1, MarketClockSnapshot,
        },
        ten_minute_context::TenMinuteBaseFeaturesV1,
    };

    use super::*;

    #[test]
    fn source_uses_a_dedicated_settlement_database() {
        let root = std::env::temp_dir().join(format!(
            "ten-minute-pricing-source-{}-{}",
            std::process::id(),
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let database = root.join("source.sqlite3");
        let mut config = Config::default();
        config.ten_minute_pricing.samples_path = root.join("samples.csv").display().to_string();
        config.ten_minute_pricing.markouts_path = root.join("markouts.csv").display().to_string();
        config.alert.microstructure_state_samples_csv_path =
            root.join("microstructure.csv").display().to_string();
        config.alert.microstructure_markouts_csv_path = root
            .join("microstructure_markouts.csv")
            .display()
            .to_string();

        let _runtime = TenMinutePricingSourceRuntime::new(&config, &database).unwrap();

        assert!(database.exists());
        assert_ne!(database, PathBuf::from(&config.settlement.database_path));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn source_writes_existing_v4_pricing_and_v3_microstructure_protocols() {
        let root = std::env::temp_dir().join(format!(
            "ten-minute-pricing-source-write-{}-{}",
            std::process::id(),
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let samples = root.join("samples.csv");
        let markouts = root.join("markouts.csv");
        let microstructure = root.join("microstructure.csv");
        let mut config = Config::default();
        config.ten_minute_pricing.sample_minutes = vec![2];
        config.ten_minute_pricing.sample_capture_max_delay_ms = 10_000;
        config.ten_minute_pricing.source_settlement_retention_hours = 1;
        config
            .ten_minute_pricing
            .source_settlement_maintenance_interval_secs = 1;
        config.ten_minute_pricing.samples_path = samples.display().to_string();
        config.ten_minute_pricing.markouts_path = markouts.display().to_string();
        config.ten_minute_candidate_mining.fair_model_path =
            root.join("missing-model.json").display().to_string();
        config.alert.microstructure_state_samples_csv_path = microstructure.display().to_string();
        config.alert.microstructure_markouts_csv_path = root
            .join("microstructure-markouts.csv")
            .display()
            .to_string();
        config.slo.artifacts_dir = root.join("slo").display().to_string();
        let mut runtime =
            TenMinutePricingSourceRuntime::new(&config, &root.join("source.sqlite3")).unwrap();

        let update = runtime.observe_snapshot(&ready_snapshot()).unwrap();

        assert!(update.pricing_ready, "{:?}", update.blockers);
        assert_eq!(update.pricing_sample_id.as_deref(), Some("tmp-v1-600000-2"));
        let sample_text = std::fs::read_to_string(&samples).unwrap();
        assert!(sample_text.starts_with("schema_version,feature_version,protocol_hash"));
        assert!(sample_text.contains("ten_minute_pricing_sample.v4"));
        let microstructure_text = std::fs::read_to_string(&microstructure).unwrap();
        assert!(microstructure_text.starts_with("schema_version,feature_version,run_id"));
        assert!(microstructure_text.contains("microstructure.v3"));
        assert!(!sample_text.contains("formal_trade"));
        let duplicate = runtime.observe_snapshot(&ready_snapshot()).unwrap();
        assert_eq!(
            duplicate.blockers,
            vec!["duplicate_or_out_of_order_snapshot"]
        );
        assert_eq!(std::fs::read_to_string(&samples).unwrap(), sample_text);
        assert_eq!(
            std::fs::read_to_string(&microstructure).unwrap(),
            microstructure_text
        );
        let mut settlement = ready_snapshot();
        let settlement_time = Utc.timestamp_millis_opt(1_200_050).single().unwrap();
        settlement.generated_at = settlement_time;
        settlement.snapshot.ten_minute_pricing = None;
        settlement.snapshot.recent_agg_trades = vec![AggTradeSnapshot {
            aggregate_trade_id: Some(42),
            first_trade_id: Some(42),
            last_trade_id: Some(42),
            ts: settlement_time,
            price: 100.8,
            quantity: 1.0,
            aggressive_buy: true,
            exchange_event_time: Some(settlement_time),
            transaction_time: Some(settlement_time),
            local_received_at: settlement_time,
            committed_frame: None,
        }];
        runtime.observe_snapshot(&settlement).unwrap();
        let markout_text = std::fs::read_to_string(&markouts).unwrap();
        assert!(markout_text.starts_with("schema_version,feature_version,protocol_hash"));
        assert!(markout_text.contains("ten_minute_pricing_markout.v4"));
        let database = root.join("source.sqlite3");
        let acknowledged_before_cleanup: i64 = rusqlite::Connection::open(&database)
            .unwrap()
            .query_row(
                "SELECT COUNT(*) FROM settlement_results WHERE acknowledged_at_ms IS NOT NULL",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert!(acknowledged_before_cleanup > 0);

        let mut maintenance_tick = settlement;
        maintenance_tick.generated_at = Utc.timestamp_millis_opt(5_000_000).single().unwrap();
        maintenance_tick.snapshot.ten_minute_pricing = None;
        maintenance_tick.snapshot.recent_agg_trades.clear();
        runtime.observe_snapshot(&maintenance_tick).unwrap();

        let acknowledged_after_cleanup: i64 = rusqlite::Connection::open(&database)
            .unwrap()
            .query_row(
                "SELECT COUNT(*) FROM settlement_results WHERE acknowledged_at_ms IS NOT NULL",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(acknowledged_after_cleanup, 0);
        let _ = std::fs::remove_dir_all(root);
    }

    fn ready_snapshot() -> LiquidityApiSnapshotV1 {
        let now = Utc.timestamp_millis_opt(720_500).single().unwrap();
        let trade_flow = TradeFlowSummary {
            price_change_10s_bps: Some(0.5),
            price_change_60s_bps: Some(1.0),
            realized_volatility_60s_bps: Some(2.0),
            realized_volatility_180s_bps: Some(3.0),
            realized_volatility_600s_bps: Some(5.0),
            realized_volatility: Default::default(),
            window_10s: TradeWindowFlow {
                aggressive_buy_qty: 12.0,
                aggressive_sell_qty: 10.0,
                net_qty: 2.0,
            },
            window_60s: TradeWindowFlow {
                aggressive_buy_qty: 60.0,
                aggressive_sell_qty: 50.0,
                net_qty: 10.0,
            },
            cvd_delta_10s: 2.0,
            cvd_delta_60s: 10.0,
            cvd_trend: CvdTrend::Up,
            price_volume_relation: PriceVolumeRelation::Consistent,
            flow_windows: Vec::new(),
            flow_decay_score: 0.2,
            multi_window_flow_state: MultiWindowFlowState::EffectiveImpulse,
        };
        let monitor = MonitorSnapshot {
            data_confidence: DataConfidence::High,
            orderbook_age_ms: Some(50),
            trade_flow: Some(trade_flow),
            tick_volume_profile: None,
            volume_profiles: Vec::new(),
            liquidation_flow: None,
            estimated_liquidation_map: None,
            retail_crowding: None,
            depth_bands: Vec::new(),
            depth_pressure: DepthPressure::BuyStrengthening,
            wall_events: Vec::new(),
        };
        let map = LiquidityMap {
            status: LiquidityStatus::Ready,
            orderbook_status: OrderBookStatus::Ready,
            current_price: 100.4,
            current_price_source: CurrentPriceSource::AggTradeLast,
            range_high: Some(101.0),
            range_low: Some(99.0),
            window_open: 100.0,
            window_high: Some(100.5),
            window_low: Some(99.9),
            orderbook_summary: Some(OrderBookSummary {
                last_update_id: 10,
                best_bid: Some(100.3),
                best_ask: Some(100.5),
                spread: Some(0.2),
                spread_bps: Some(19.92),
                visible_bid_notional_usdt: 1_000_000.0,
                visible_ask_notional_usdt: 900_000.0,
                visible_bid_quantity: 10_000.0,
                visible_ask_quantity: 9_000.0,
                visible_bid_levels: 100,
                visible_ask_levels: 100,
                top_bids: Vec::new(),
                top_asks: Vec::new(),
            }),
            above: Vec::new(),
            below: Vec::new(),
            structure_profiles: Vec::new(),
            monitor: Some(monitor.clone()),
        };
        LiquidityApiSnapshotV1 {
            agg_trade_transport: None,
            schema_version: "v1".into(),
            generated_at: now,
            symbol: "BTCUSDT".into(),
            refresh_ms: 500,
            snapshot: LiquiditySnapshotPayloadV1 {
                liquidity_map: map,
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
                    max_total_latency_ms: Some(50),
                    max_orderbook_age_ms: Some(50),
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
                open_interest: Default::default(),
                ten_minute_pricing: Some(TenMinuteBaseFeaturesV1 {
                    generated_at_ms: now.timestamp_millis(),
                    ready: true,
                    blockers: Vec::new(),
                    window_start_ms: 600_000,
                    target_settlement_ms: 1_200_000,
                    strike_price: Some(100.0),
                    current_price: Some(100.4),
                    distance_to_strike_bps: Some(39.92),
                    remaining_secs: 479,
                    window_progress: 0.2008,
                    remaining_volatility_bps: Some(20.0),
                    z_to_strike: Some(1.996),
                    ..Default::default()
                }),
                signal_age_ms: Some(0),
                is_execution_grade: true,
            },
        }
    }
}
