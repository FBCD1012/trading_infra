use chrono::{TimeZone, Utc};
use tokio::time::{self, Duration};
use tracing::warn;

use super::{App, alpha_event_tape::AlphaEventLiquidityTape, market_data::initialize_live_window};
use crate::{
    buffer::rolling::RollingBuffer,
    config::Config,
    exchange::binance_rest::BinanceRestClient,
    settlement::{AdapterRegistry, SettlementDispatcher, SettlementKernel, SqliteSettlementStore},
    state::classifier::{HealthStatus, HysteresisState},
    strategy::liquidity_link::StrategyLiquidityLink,
};

fn spawn_settlement_maintenance(config: &Config) -> tokio::task::JoinHandle<()> {
    let database_path = config.settlement.database_path.clone();
    let busy_timeout_ms = config.settlement.busy_timeout_ms;
    let retention_ms = config
        .settlement
        .retention_days
        .min((i64::MAX as u64) / 86_400_000)
        .saturating_mul(86_400_000) as i64;
    let interval_secs = config.settlement.maintenance_interval_secs;
    let cleanup_batch_size = config.settlement.cleanup_batch_size;
    tokio::spawn(async move {
        let mut ticker = time::interval(Duration::from_secs(interval_secs));
        // Do not compete with startup settlement registration. The first pass
        // is deliberately delayed and then runs on its own SQLite connection.
        ticker.tick().await;
        loop {
            ticker.tick().await;
            let database_path = database_path.clone();
            let result = tokio::task::spawn_blocking(move || {
                let mut store = SqliteSettlementStore::open(&database_path, busy_timeout_ms)?;
                let cutoff_ms = Utc::now().timestamp_millis().saturating_sub(retention_ms);
                store.cleanup_acknowledged_before(cutoff_ms, cleanup_batch_size)
            })
            .await;
            match result {
                Ok(Ok(stats)) if stats.skipped_missing_indexes => warn!(
                    "settlement retention skipped: maintenance indexes are missing; stop services and run settlement-maintain"
                ),
                Ok(Ok(stats)) if stats.skipped_busy => {
                    tracing::debug!("settlement retention skipped: database writer is busy");
                }
                Ok(Ok(stats))
                    if stats.tasks_deleted > 0 || stats.shadow_comparisons_deleted > 0 =>
                {
                    tracing::info!(
                        tasks_deleted = stats.tasks_deleted,
                        shadow_comparisons_deleted = stats.shadow_comparisons_deleted,
                        "settlement retention maintenance completed"
                    );
                    if !stats.checkpoint_attempted {
                        warn!("settlement passive WAL checkpoint could not be completed");
                    }
                }
                Ok(Ok(_)) => {}
                Ok(Err(error)) => warn!("settlement retention maintenance failed: {error:#}"),
                Err(error) => warn!("settlement retention maintenance task failed: {error}"),
            }
        }
    })
}

impl App {
    pub(super) async fn bootstrap(
        config: Config,
        liquidity_link: StrategyLiquidityLink,
        quiet_startup: bool,
    ) -> anyhow::Result<Self> {
        let rest = BinanceRestClient::with_proxy(config.liquidity.binance_proxy_url.as_deref());
        if !quiet_startup {
            println!("[bootstrap] market REST seeds scheduled for background recovery");
        }
        let futures_1m: RollingBuffer<crate::types::Candle> =
            RollingBuffer::new(config.lookback.kline_1m);
        let futures_5m: RollingBuffer<crate::types::Candle> =
            RollingBuffer::new(config.lookback.kline_5m);
        let futures_15m: RollingBuffer<crate::types::Candle> =
            RollingBuffer::new(config.lookback.kline_15m);
        let spot_1m: RollingBuffer<crate::types::Candle> =
            RollingBuffer::new(config.lookback.spot_1m);
        let oi_points: RollingBuffer<crate::types::OiPoint> =
            RollingBuffer::new(config.lookback.oi_5m);
        let funding_points = Vec::new();

        let current_time = futures_1m
            .last()
            .and_then(|c| Utc.timestamp_millis_opt(c.close_time).single())
            .unwrap_or_else(Utc::now);
        let oi_last_update = oi_points
            .last()
            .and_then(|p| Utc.timestamp_millis_opt(p.ts).single());
        let (live_window, force_warming_up) =
            initialize_live_window(&config, &futures_1m, current_time);

        let (sample_storage_maintenance, sample_storage_maintenance_task) =
            crate::storage::StorageMaintenance::start(8);
        let alpha_event_tape = AlphaEventLiquidityTape::new_with_storage_maintenance(
            &config,
            Some(sample_storage_maintenance.clone()),
        );
        let alpha_context_samples = super::AlphaContextSampleCollector::new(&config);
        let microstructure_sample_collector =
            super::MicrostructureSampleCollector::new_with_storage_maintenance(
                &config,
                Some(sample_storage_maintenance.clone()),
            );
        let polymarket_research_context =
            super::PolymarketResearchContextCollector::new_with_storage_maintenance(
                &config,
                Some(sample_storage_maintenance.clone()),
            );
        let cross_market_probability = super::CrossMarketProbabilityCollector::new(&config);
        let ten_minute_pricing = super::TenMinutePricingCollector::new(&config);
        let ten_minute_m0_probability =
            super::M0ProbabilityRuntime::new(&config.ten_minute_m0_probability);
        let poly_two_leg_samples = super::PolyTwoLegSampleCollector::new(&config);
        let alpha_paper_mode = config
            .settlement
            .mode(crate::config::SettlementLane::AlphaPaper);
        let pending_alpha_paper_settlements =
            if alpha_paper_mode == crate::config::SettlementLaneMode::Kernel {
                Vec::new()
            } else {
                super::load_pending_alpha_paper_settlements(&config)
            };
        let runtime_recorder =
            super::RuntimeRecorder::new_async(&config, sample_storage_maintenance.clone());
        let (alpha_paper_settled, alpha_paper_wins) =
            super::paper_settlement::load_alpha_paper_counters(&config);
        let settlement_kernel = SettlementKernel::new(SqliteSettlementStore::open(
            &config.settlement.database_path,
            config.settlement.busy_timeout_ms,
        )?);
        let mut adapter_registry = AdapterRegistry::new();
        let ten_minute_mode = config
            .settlement
            .mode(crate::config::SettlementLane::TenMinutePricing);
        if ten_minute_mode != crate::config::SettlementLaneMode::Legacy {
            adapter_registry.register(Box::new(
                super::ten_minute_pricing_settlement::TenMinutePricingSettlementAdapter::new(
                    std::path::PathBuf::from(&config.ten_minute_pricing.markouts_path),
                    ten_minute_mode,
                ),
            ))?;
        }
        let poly_two_leg_mode = config
            .settlement
            .mode(crate::config::SettlementLane::PolyTwoLeg);
        if poly_two_leg_mode != crate::config::SettlementLaneMode::Legacy {
            adapter_registry.register(Box::new(
                super::poly_two_leg_settlement::PolyTwoLegSettlementAdapter::new(
                    &config,
                    poly_two_leg_mode,
                ),
            ))?;
        }
        let cross_market_mode = config
            .settlement
            .mode(crate::config::SettlementLane::CrossMarketProbability);
        if cross_market_mode != crate::config::SettlementLaneMode::Legacy {
            adapter_registry.register(Box::new(
                super::cross_market_probability_settlement::CrossMarketProbabilitySettlementAdapter::new(
                    std::path::PathBuf::from(
                        &config.cross_market_probability.signals_csv_path,
                    ),
                    cross_market_mode,
                ),
            ))?;
        }
        let alpha_context_mode = config
            .settlement
            .mode(crate::config::SettlementLane::AlphaContext);
        if alpha_context_mode != crate::config::SettlementLaneMode::Legacy {
            adapter_registry.register(Box::new(
                super::alpha_context_settlement::AlphaContextSettlementAdapter::new(
                    std::path::PathBuf::from(&config.alert.alpha_context_markouts_csv_path),
                    crate::storage::StorageRetention {
                        max_file_bytes: config.storage.max_file_bytes,
                        max_archives: config.storage.max_archives,
                    },
                    alpha_context_mode,
                ),
            ))?;
        }
        if alpha_paper_mode != crate::config::SettlementLaneMode::Legacy {
            adapter_registry.register(Box::new(
                super::paper_settlement::AlphaPaperSettlementAdapter::new(
                    &config,
                    alpha_paper_mode,
                ),
            ))?;
        }
        let microstructure_mode = config
            .settlement
            .mode(crate::config::SettlementLane::Microstructure);
        if microstructure_mode != crate::config::SettlementLaneMode::Legacy {
            adapter_registry.register(Box::new(
                super::microstructure_settlement::MicrostructureSettlementAdapter::new(
                    &config,
                    microstructure_mode,
                ),
            ))?;
        }
        let settlement_dispatcher = SettlementDispatcher::new(
            SqliteSettlementStore::open(
                &config.settlement.database_path,
                config.settlement.busy_timeout_ms,
            )?,
            adapter_registry,
            config.settlement.delivery_retry_base_ms,
            config.settlement.delivery_retry_max_ms,
        );
        let settlement_maintenance_task = spawn_settlement_maintenance(&config);
        Ok(Self {
            config,
            rest,
            futures_1m,
            futures_5m,
            futures_15m,
            spot_1m,
            oi_points,
            funding_points,
            liquidity_link,
            live_window,
            health: HealthStatus {
                futures_last_update: current_time,
                spot_last_update: current_time,
                oi_last_update,
                warming_up: force_warming_up,
                ws_reconnecting: false,
            },
            hysteresis: HysteresisState::new(),
            last_scan_key: None,
            last_idle_display_minute: None,
            pending_alpha_paper_settlements,
            alpha_paper_kernel_registrations: Vec::new(),
            alpha_registration_ready_since: None,
            storage_maintenance: Some(sample_storage_maintenance),
            storage_maintenance_task: Some(sample_storage_maintenance_task),
            alpha_event_tape,
            alpha_window_events: Default::default(),
            alpha_context_samples,
            microstructure_sample_collector,
            polymarket_research_context,
            cross_market_probability,
            ten_minute_pricing,
            ten_minute_m0_probability,
            poly_two_leg_samples,
            alpha_paper_settled,
            alpha_paper_wins,
            latest_estimated_liquidation_map: None,
            latest_market_regime: Default::default(),
            latest_heartbeat_decision: None,
            latest_retail_crowding: None,
            retail_crowding_display: Default::default(),
            runtime_recorder,
            long_liquidation_zone_tracker: Default::default(),
            short_liquidation_zone_tracker: Default::default(),
            quiet_startup,
            settlement_kernel,
            settlement_dispatcher,
            settlement_maintenance_task: Some(settlement_maintenance_task),
        })
    }
}
