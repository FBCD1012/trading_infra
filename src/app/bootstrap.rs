use chrono::{TimeZone, Utc};
use tracing::warn;

use super::{
    App, alpha_event_tape::AlphaEventLiquidityTape, market_data::initialize_live_window,
    warmup::closed_recent_seed,
};
use crate::{
    buffer::rolling::RollingBuffer,
    config::Config,
    exchange::binance_rest::BinanceRestClient,
    settlement::{AdapterRegistry, SettlementDispatcher, SettlementKernel, SqliteSettlementStore},
    state::classifier::{HealthStatus, HysteresisState},
    strategy::liquidity_link::StrategyLiquidityLink,
};

impl App {
    pub(super) async fn bootstrap(
        config: Config,
        liquidity_link: StrategyLiquidityLink,
        quiet_startup: bool,
    ) -> anyhow::Result<Self> {
        let rest = BinanceRestClient::new();
        if !quiet_startup {
            println!("[bootstrap] fetching futures 1m seed...");
        }
        let seed_now = Utc::now();
        let futures_seed = match rest
            .fetch_continuous_klines(
                &config.futures_pair,
                &config.futures_contract_type,
                "1m",
                config.lookback.kline_1m.saturating_add(1),
            )
            .await
        {
            Ok(candles) => closed_recent_seed(candles, config.lookback.kline_1m, seed_now),
            Err(err) => {
                warn!("failed to seed futures 1m candles: {err:#}");
                if !quiet_startup {
                    println!(
                        "[bootstrap] futures 1m seed unavailable; continuing in warming-up mode"
                    );
                }
                Vec::new()
            }
        };
        let (futures_seed_5m, futures_seed_15m, spot_seed, oi_seed, funding_points) =
            if futures_seed.is_empty() {
                if !quiet_startup {
                    println!(
                        "[bootstrap] skipping remaining REST seeds because primary futures seed failed"
                    );
                }
                (Vec::new(), Vec::new(), Vec::new(), Vec::new(), Vec::new())
            } else {
                if !quiet_startup {
                    println!("[bootstrap] fetching futures 5m seed...");
                }
                let futures_seed_5m = rest
                    .fetch_continuous_klines(
                        &config.futures_pair,
                        &config.futures_contract_type,
                        "5m",
                        config.lookback.kline_5m.saturating_add(1),
                    )
                    .await
                    .map(|candles| closed_recent_seed(candles, config.lookback.kline_5m, seed_now))
                    .unwrap_or_default();
                if !quiet_startup {
                    println!("[bootstrap] fetching futures 15m seed...");
                }
                let futures_seed_15m = rest
                    .fetch_continuous_klines(
                        &config.futures_pair,
                        &config.futures_contract_type,
                        "15m",
                        config.lookback.kline_15m.saturating_add(1),
                    )
                    .await
                    .map(|candles| closed_recent_seed(candles, config.lookback.kline_15m, seed_now))
                    .unwrap_or_default();
                if !quiet_startup {
                    println!("[bootstrap] fetching spot 1m seed...");
                }
                let spot_seed = rest
                    .fetch_spot_klines(
                        &config.spot_symbol,
                        "1m",
                        config.lookback.spot_1m.saturating_add(1),
                    )
                    .await
                    .map(|candles| closed_recent_seed(candles, config.lookback.spot_1m, seed_now))
                    .unwrap_or_default();
                if !quiet_startup {
                    println!("[bootstrap] fetching OI history...");
                }
                let oi_seed = rest
                    .fetch_open_interest_hist(&config.futures_pair, "5m", config.lookback.oi_5m)
                    .await
                    .unwrap_or_default();
                if !quiet_startup {
                    println!("[bootstrap] fetching funding history...");
                }
                let funding_points = rest
                    .fetch_funding_rate(&config.futures_pair, 21)
                    .await
                    .unwrap_or_default();
                (
                    futures_seed_5m,
                    futures_seed_15m,
                    spot_seed,
                    oi_seed,
                    funding_points,
                )
            };

        let mut futures_1m = RollingBuffer::new(config.lookback.kline_1m);
        for candle in futures_seed {
            futures_1m.push(candle);
        }
        let mut futures_5m = RollingBuffer::new(config.lookback.kline_5m);
        for candle in futures_seed_5m {
            futures_5m.push(candle);
        }
        let mut futures_15m = RollingBuffer::new(config.lookback.kline_15m);
        for candle in futures_seed_15m {
            futures_15m.push(candle);
        }
        let mut spot_1m = RollingBuffer::new(config.lookback.spot_1m);
        for candle in spot_seed {
            spot_1m.push(candle);
        }
        let mut oi_points = RollingBuffer::new(config.lookback.oi_5m);
        for point in oi_seed {
            oi_points.push(point);
        }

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
        })
    }
}
