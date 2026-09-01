use super::*;

pub(super) async fn dispatch(command: Command) -> anyhow::Result<()> {
    match command {
        Command::CrowdEntryForecast {
            config,
            liquidity_url,
            output_dir,
        } => {
            let config = load_required_config(&config)?;
            crowd_entry::run(config, liquidity_url, output_dir).await?;
        }

        Command::Run {
            config,
            dry_run,
            liquidity_snapshot_url,
            quiet_startup,
        } => {
            let mut config = load_required_config(&config)?;
            if dry_run {
                config.dry_run = true;
            }
            let liquidity_link = liquidity_snapshot_url
                .map(StrategyLiquidityLink::http)
                .unwrap_or_else(StrategyLiquidityLink::disabled);
            app::run(config, liquidity_link, quiet_startup).await?;
        }

        Command::Liquidity {
            config,
            watch,
            output,
            interval_secs,
            interval_ms,
        } => {
            validate_liquidity_output_mode(watch, output)?;
            let config = load_required_config(&config)?;
            if watch {
                let refresh_interval_ms = interval_secs
                    .map(|secs| secs.saturating_mul(1_000))
                    .unwrap_or(interval_ms);
                match output {
                    LiquidityOutputMode::Text => {
                        runtime::watch_liquidity(config, refresh_interval_ms).await?
                    }
                    LiquidityOutputMode::JsonStream => {
                        runtime::watch_liquidity_json_stream(config, refresh_interval_ms).await?
                    }
                    LiquidityOutputMode::LatencyJsonStream => {
                        runtime::watch_liquidity_latency_json_stream(config, refresh_interval_ms)
                            .await?
                    }
                    LiquidityOutputMode::Json => unreachable!("validated above"),
                }
            } else {
                match output {
                    LiquidityOutputMode::Text => runtime::print_liquidity_once(config).await?,
                    LiquidityOutputMode::Json => runtime::print_liquidity_json_once(config).await?,
                    LiquidityOutputMode::JsonStream => {
                        anyhow::bail!("`--output json-stream` 只能与 `--watch` 一起使用")
                    }
                    LiquidityOutputMode::LatencyJsonStream => {
                        anyhow::bail!("`--output latency-json-stream` 只能与 `--watch` 一起使用")
                    }
                }
            }
        }

        Command::LiquidityServe {
            config,
            bind,
            interval_ms,
        } => {
            let config = load_required_config(&config)?;
            runtime::serve_liquidity(config, bind, interval_ms).await?;
        }

        Command::TenMinutePricingSource {
            config,
            liquidity_url,
            database,
            interval_ms,
            stale_after_ms,
            once,
        } => {
            let config = load_required_config(&config)?;
            app::run_ten_minute_pricing_source(
                config,
                liquidity_url,
                database,
                interval_ms,
                stale_after_ms,
                once,
            )
            .await?;
        }

        Command::PolymarketProbability {
            config,
            asset_ids,
            output,
        } => {
            let config = load_required_config(&config)
                .with_context(|| format!("failed to load Polymarket config {config}"))?;
            app::run_polymarket_probability_collector(config, asset_ids, output).await?;
        }

        Command::TenMinuteM0Probability {
            config,
            once,
            interval_ms,
        } => {
            let config = load_required_config(&config)?;
            trading_runtime::ten_minute_m0_monitor::run_ten_minute_m0_probability_monitor(
                std::path::Path::new(&config.ten_minute_m0_probability.runtime_state_path),
                once,
                interval_ms,
            )
            .await?;
        }

        _ => unreachable!("non-runtime command routed to runtime dispatcher"),
    }
    Ok(())
}

pub(crate) fn validate_liquidity_output_mode(
    watch: bool,
    output: LiquidityOutputMode,
) -> anyhow::Result<()> {
    if watch && output == LiquidityOutputMode::Json {
        anyhow::bail!("`liquidity --watch` 不能搭配 `--output json`，请使用 `--output json-stream`")
    }
    if !watch && output == LiquidityOutputMode::JsonStream {
        anyhow::bail!("`--output json-stream` 只能与 `--watch` 一起使用")
    }
    if !watch && output == LiquidityOutputMode::LatencyJsonStream {
        anyhow::bail!("`--output latency-json-stream` 只能与 `--watch` 一起使用")
    }
    Ok(())
}
