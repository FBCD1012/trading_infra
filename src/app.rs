use std::{
    fs::{File, OpenOptions},
    future::Future,
    io::{BufRead, BufReader, Write},
    path::PathBuf,
    time::Instant,
};

use anyhow::Context;
use chrono::{DateTime, Local, TimeZone, Timelike, Utc};
use serde::Serialize;
use tokio::{
    sync::mpsc,
    time::{Duration, interval, sleep, timeout},
};
use tracing::{debug, info, warn};

use crate::{
    alert::telegram::{
        append_decision_log, append_liquidity_readiness_log, format_alert, send_telegram_message,
    },
    alpha::{AlphaDecision, AlphaExpectancyGrade, select_best_alpha_decision},
    buffer::rolling::RollingBuffer,
    config::Config,
    exchange::{
        binance_rest::BinanceRestClient,
        binance_ws::{
            FUTURES_MARKET_STREAM_IDLE_TIMEOUT, MarketStreamMessage,
            SPOT_MARKET_STREAM_IDLE_TIMEOUT, build_continuous_stream_name, build_spot_stream_name,
            candle_from_kline, combined_stream_url, subscribe_market_stream,
        },
    },
    features::engine::build_feature_snapshot,
    liquidity::{
        domain::types::{CurrentPriceSource, DataConfidence, OrderBookStatus},
        service::contracts::{LiquidityApiEventPayloadV1, LiquidityApiEventV1},
    },
    state::classifier::{HealthStatus, HysteresisState, data_health, evaluate_market},
    strategy::liquidity_link::StrategyLiquidityLink,
    types::{
        AlertSeverity, Candle, DataHealth, FundingPoint, LiquidityReadinessDiagnostics,
        LiveWindowState, MarketAdvice, MarketDecision, MarketDirection, OiPoint,
    },
};

#[cfg(test)]
use crate::market_structure::evaluate_market_structure;

const DEFAULT_FUTURES_WS_BASES: &[&str] = &["wss://fstream.binance.com/market"];
const DEFAULT_SPOT_WS_BASES: &[&str] = &[
    "wss://stream.binance.com:443",
    "wss://data-stream.binance.vision",
];
const MAX_ALPHA_PRICE_AGE: Duration = Duration::from_secs(2);
const MAX_ALPHA_LIQUIDITY_AGE: Duration = Duration::from_secs(2);

#[derive(Debug, Clone)]
struct RealtimeLiquidityUpdate {
    price: f64,
    price_source: CurrentPriceSource,
    generated_at: DateTime<Utc>,
}

pub async fn run(
    config: Config,
    liquidity_link: StrategyLiquidityLink,
    quiet_startup: bool,
) -> anyhow::Result<()> {
    if quiet_startup {
        println!(
            "策略服务启动：{} {}，模式={}",
            config.futures_pair,
            config.futures_contract_type,
            if config.dry_run {
                "dry-run 观察"
            } else {
                "live 推送"
            }
        );
    } else {
        println!(
            "[startup] bootstrapping pair={} contract_type={} spot_symbol={} dry_run={}",
            config.futures_pair, config.futures_contract_type, config.spot_symbol, config.dry_run
        );
    }
    let mut app = App::bootstrap(config, liquidity_link, quiet_startup).await?;
    app.print_startup_summary();
    app.run().await
}

struct App {
    config: Config,
    rest: BinanceRestClient,
    futures_1m: RollingBuffer<Candle>,
    futures_5m: RollingBuffer<Candle>,
    futures_15m: RollingBuffer<Candle>,
    spot_1m: RollingBuffer<Candle>,
    oi_points: RollingBuffer<OiPoint>,
    _funding_points: Vec<FundingPoint>,
    liquidity_link: StrategyLiquidityLink,
    live_window: LiveWindowState,
    health: HealthStatus,
    hysteresis: HysteresisState,
    last_scan_key: Option<(i64, u32)>,
    last_idle_display_minute: Option<i64>,
    pending_alpha_paper_settlements: Vec<PendingAlphaPaperSettlement>,
    alpha_paper_settled: usize,
    alpha_paper_wins: usize,
    quiet_startup: bool,
}

#[derive(Debug, Clone)]
struct PendingAlphaPaperSettlement {
    signal_id: String,
    signal_ts: i64,
    settle_due_ts: i64,
    alpha_label: String,
    direction: MarketDirection,
    grade: AlphaExpectancyGrade,
    score: u32,
    expectancy_r: f64,
    win_rate: f64,
    risk_bps: f64,
    payout_r: f64,
    max_hold_minutes: usize,
    entry_price: f64,
    scan_minute: u32,
    kline_ts: i64,
    liquidity_generated_at: Option<DateTime<Utc>>,
    liquidity_age_ms_at_signal: Option<i64>,
    period: String,
    entry_reason: String,
    decision_reasons: String,
    signal_reasons: String,
    alpha_blockers: String,
    liquidity_confirmed: bool,
    liquidity_blockers: String,
    data_health: String,
    kline_structure: String,
    kline_quality_score: u32,
    kline_position_in_range: Option<f64>,
    supertrend_1m: String,
    supertrend_5m: String,
    pullback_summary: String,
    liquidity_summary: String,
    feature_snapshot_json: String,
    alpha_candidates_json: String,
    liquidity_snapshot_json: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct WarmupStatus {
    futures_1m_have: usize,
    futures_1m_required: usize,
    spot_1m_have: usize,
    spot_1m_required: usize,
}

#[derive(Debug, Clone, PartialEq)]
struct OiRefreshOutcome {
    point: Option<OiPoint>,
    error: Option<String>,
    attempts: usize,
}

impl WarmupStatus {
    fn from_lengths(config: &Config, futures_1m_len: usize, spot_1m_len: usize) -> Self {
        Self {
            futures_1m_have: futures_1m_len,
            futures_1m_required: futures_1m_warmup_required(config),
            spot_1m_have: spot_1m_len,
            spot_1m_required: spot_1m_warmup_required(config),
        }
    }

    fn is_complete(&self) -> bool {
        self.futures_1m_have >= self.futures_1m_required
            && self.spot_1m_have >= self.spot_1m_required
    }

    fn remaining_minutes(&self) -> usize {
        self.futures_1m_required
            .saturating_sub(self.futures_1m_have)
            .max(self.spot_1m_required.saturating_sub(self.spot_1m_have))
    }

    fn progress_label(&self) -> String {
        format!(
            "合约1m {}/{}, 现货1m {}/{}, 预计约{}分钟",
            self.futures_1m_have.min(self.futures_1m_required),
            self.futures_1m_required,
            self.spot_1m_have.min(self.spot_1m_required),
            self.spot_1m_required,
            self.remaining_minutes()
        )
    }
}

fn futures_1m_warmup_required(config: &Config) -> usize {
    [
        config.kline_structure.window,
        99,
        config.ema.slow + config.ema.slope_window,
        config.atr.period + config.atr.spike_window,
        config.fakeout.range_window + config.fakeout.confirm_bars + 1,
        60,
    ]
    .into_iter()
    .max()
    .unwrap_or(config.kline_structure.window)
}

fn spot_1m_warmup_required(_config: &Config) -> usize {
    60
}

fn closed_recent_seed(mut candles: Vec<Candle>, limit: usize, now: DateTime<Utc>) -> Vec<Candle> {
    let now_ms = now.timestamp_millis();
    candles.retain(|candle| candle.is_closed && candle.close_time <= now_ms);
    candles.sort_by_key(|candle| candle.open_time);
    candles.dedup_by_key(|candle| candle.open_time);
    if candles.len() > limit {
        candles.split_off(candles.len() - limit)
    } else {
        candles
    }
}

fn push_closed_candle(buffer: &mut RollingBuffer<Candle>, candle: Candle) {
    if candle.is_closed {
        buffer.push_or_replace_latest_by_key(candle, |candle| candle.open_time);
    }
}

impl App {
    async fn bootstrap(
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

        Ok(Self {
            config,
            rest,
            futures_1m,
            futures_5m,
            futures_15m,
            spot_1m,
            oi_points,
            _funding_points: funding_points,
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
            pending_alpha_paper_settlements: Vec::new(),
            alpha_paper_settled: 0,
            alpha_paper_wins: 0,
            quiet_startup,
        })
    }

    async fn run(&mut self) -> anyhow::Result<()> {
        let (tx, mut rx) = mpsc::channel(512);
        let futures_streams = vec![
            build_continuous_stream_name(
                &self.config.futures_pair,
                &self.config.futures_contract_type,
                "1m",
            ),
            build_continuous_stream_name(
                &self.config.futures_pair,
                &self.config.futures_contract_type,
                "5m",
            ),
            build_continuous_stream_name(
                &self.config.futures_pair,
                &self.config.futures_contract_type,
                "15m",
            ),
        ];
        let spot_streams = vec![build_spot_stream_name(&self.config.spot_symbol, "1m")];
        let futures_urls = market_stream_urls(
            std::env::var("BINANCE_FUTURES_WS").ok(),
            DEFAULT_FUTURES_WS_BASES,
            &futures_streams,
        );
        let spot_urls = market_stream_urls(
            std::env::var("BINANCE_SPOT_WS").ok(),
            DEFAULT_SPOT_WS_BASES,
            &spot_streams,
        );
        if self.quiet_startup {
            println!("行情连接已启动：实时 Alpha 评估中");
        } else {
            println!(
                "[runtime] futures_stream={} spot_stream={} dry_run={} realtime_alpha=true background_window_minutes={:?}",
                format_stream_urls_for_log(&futures_urls),
                format_stream_urls_for_log(&spot_urls),
                self.config.dry_run,
                self.config.scan_minutes
            );
        }
        tokio::spawn({
            let sender = tx.clone();
            let quiet_startup = self.quiet_startup;
            run_market_stream_with_reconnect(futures_urls, sender, true, quiet_startup)
        });
        tokio::spawn({
            let sender = tx.clone();
            let quiet_startup = self.quiet_startup;
            run_market_stream_with_reconnect(spot_urls, sender, false, quiet_startup)
        });

        let (oi_refresh_tx, mut oi_refresh_rx) = mpsc::channel::<OiRefreshOutcome>(8);
        let (liquidity_event_tx, mut liquidity_event_rx) =
            mpsc::channel::<RealtimeLiquidityUpdate>(256);
        if let Some(events_endpoint) = self.liquidity_link.events_endpoint() {
            spawn_liquidity_event_stream(events_endpoint, liquidity_event_tx, self.quiet_startup);
        }
        let mut oi_refresh_in_flight = false;
        let mut oi_interval = interval(Duration::from_secs(self.config.oi.refresh_interval_secs));
        let mut scan_interval =
            interval(Duration::from_secs(if self.quiet_startup { 5 } else { 15 }));
        loop {
            tokio::select! {
                maybe_msg = rx.recv() => {
                    if let Some(msg) = maybe_msg {
                        self.handle_market_stream(msg)?;
                    }
                }
                Some(outcome) = oi_refresh_rx.recv() => {
                    oi_refresh_in_flight = false;
                    self.handle_open_interest_refresh_outcome(outcome);
                }
                Some(update) = liquidity_event_rx.recv() => {
                    self.apply_realtime_price_update(update);
                    self.settle_due_alpha_paper_samples()?;
                }
                _ = oi_interval.tick() => {
                    if oi_refresh_in_flight {
                        warn!(
                            "open interest refresh skipped because previous refresh is still running; oi_age={}",
                            format_oi_age(self.health.oi_last_update, Utc::now())
                        );
                    } else {
                        oi_refresh_in_flight = true;
                        spawn_open_interest_refresh(
                            self.rest.clone(),
                            self.config.futures_pair.clone(),
                            oi_refresh_timeout(&self.config),
                            oi_refresh_retry_delays(&self.config),
                            oi_refresh_tx.clone(),
                        );
                    }
                }
                _ = scan_interval.tick() => {
                    self.maybe_scan().await?;
                }
            }
        }
    }

    fn print_startup_summary(&self) {
        if self.quiet_startup {
            println!(
                "策略模式：实时 Alpha；窗口第{}分钟",
                self.live_window.minute_in_window
            );
            println!(
                "启动历史种子：合约1m={} / 5m={} / 15m={}，现货1m={}，OI={}；决策日志={}",
                self.futures_1m.len(),
                self.futures_5m.len(),
                self.futures_15m.len(),
                self.spot_1m.len(),
                self.oi_points.len(),
                self.config.alert.decision_log_path
            );
            println!(
                "样本参考：合约1m建议>={}根已收K（35K结构+EMA99），现货1m建议>={}根已收K（确认过滤）；不足也会实时运行",
                futures_1m_warmup_required(&self.config),
                spot_1m_warmup_required(&self.config)
            );
            return;
        }
        println!(
            "[startup] futures_1m={} futures_5m={} futures_15m={} spot_1m={} oi={} minute_in_window={} window_ret={:.4} dry_run={}",
            self.futures_1m.len(),
            self.futures_5m.len(),
            self.futures_15m.len(),
            self.spot_1m.len(),
            self.oi_points.len(),
            self.live_window.minute_in_window,
            self.live_window.window_ret,
            self.config.dry_run
        );
        println!(
            "[startup] background_window_minutes={:?} log_path={}",
            self.config.scan_minutes, self.config.alert.decision_log_path
        );
    }

    fn handle_open_interest_refresh_outcome(&mut self, outcome: OiRefreshOutcome) {
        if let Some(point) = outcome.point {
            self.health.oi_last_update = Utc.timestamp_millis_opt(point.ts).single();
            self.oi_points.push(point);
            if outcome.attempts > 1 {
                info!(
                    "open interest refresh recovered after {} attempts",
                    outcome.attempts
                );
            }
            return;
        }

        warn!(
            "open interest refresh failed after {} attempts; oi_age={}: {}",
            outcome.attempts,
            format_oi_age(self.health.oi_last_update, Utc::now()),
            outcome
                .error
                .unwrap_or_else(|| "unknown open interest refresh error".to_string())
        );
    }

    fn handle_market_stream(&mut self, msg: MarketStreamMessage) -> anyhow::Result<()> {
        match msg {
            MarketStreamMessage::Futures(event) => {
                let candle = candle_from_kline(&event.kline)?;
                let ts = Utc
                    .timestamp_millis_opt(event.event_time)
                    .single()
                    .context("invalid futures event time")?;
                self.health.futures_last_update = ts;
                if event.kline.interval == "1m" {
                    self.update_live_window(&candle, ts);
                    self.settle_due_alpha_paper_samples()?;
                }
                if candle.is_closed {
                    match event.kline.interval.as_str() {
                        "1m" => push_closed_candle(&mut self.futures_1m, candle),
                        "5m" => push_closed_candle(&mut self.futures_5m, candle),
                        "15m" => push_closed_candle(&mut self.futures_15m, candle),
                        _ => {}
                    }
                }
            }
            MarketStreamMessage::Spot(event) => {
                let candle = candle_from_kline(&event.kline)?;
                let ts = Utc
                    .timestamp_millis_opt(event.event_time)
                    .single()
                    .context("invalid spot event time")?;
                self.health.spot_last_update = ts;
                if candle.is_closed {
                    push_closed_candle(&mut self.spot_1m, candle);
                }
            }
            MarketStreamMessage::AggTrade(_) => {}
        }
        Ok(())
    }

    fn update_live_window(&mut self, candle: &Candle, ts: chrono::DateTime<Utc>) {
        let minute_in_window = ts.minute() % self.config.event_window.length;
        if minute_in_window == 0 {
            self.live_window.window_open = candle.open;
            self.live_window.window_cross_count = 0;
        }
        let previous_price = self.live_window.current_price;
        self.live_window.current_price = candle.close;
        self.live_window.minute_in_window = minute_in_window;
        self.live_window.last_update = ts;
        self.live_window.price_last_update = ts;
        self.live_window.price_source = if candle.is_closed {
            CurrentPriceSource::ContinuousKlineClosedClose
        } else {
            CurrentPriceSource::ContinuousKlineLiveClose
        };
        self.live_window.window_ret = if self.live_window.window_open.abs() <= f64::EPSILON {
            0.0
        } else {
            candle.close / self.live_window.window_open - 1.0
        };
        if (previous_price < self.live_window.window_open
            && candle.close >= self.live_window.window_open)
            || (previous_price > self.live_window.window_open
                && candle.close <= self.live_window.window_open)
        {
            self.live_window.window_cross_count += 1;
        }
    }

    fn apply_realtime_price_from_liquidity(
        &mut self,
        snapshot: &crate::liquidity::service::contracts::LiquidityApiSnapshotV1,
    ) {
        update_live_window_realtime_price(&mut self.live_window, snapshot);
    }

    fn apply_realtime_price_update(&mut self, update: RealtimeLiquidityUpdate) {
        update_live_window_realtime_price_from_parts(
            &mut self.live_window,
            update.price,
            update.price_source,
            update.generated_at,
        );
    }

    fn register_alpha_paper_sample(&mut self, decision: &MarketDecision) {
        let Some(alpha) = decision.alpha_decision.as_ref() else {
            return;
        };
        let entry_price = alpha
            .plan
            .as_ref()
            .map(|plan| plan.entry_price)
            .unwrap_or(self.live_window.current_price);
        if entry_price <= 0.0 {
            warn!("skip alpha paper sample because entry price is invalid: {entry_price}");
            return;
        }
        let registration_blockers = alpha_paper_registration_blockers(decision, &self.live_window);
        if !registration_blockers.is_empty() {
            let blockers = registration_blockers.join("；");
            if self.quiet_startup {
                println!(
                    "[纸面跳过] {} {} | {}",
                    alpha.signal.rule_label,
                    cn_direction(alpha.signal.direction),
                    blockers
                );
            } else {
                warn!("skip alpha paper sample because freshness gate failed: {blockers}");
            }
            return;
        }

        let signal_ts = self.live_window.price_last_update.timestamp_millis();
        let max_hold_minutes = 10;
        let signal_id = format!(
            "{}:{}:{}",
            signal_ts,
            alpha.signal.rule_label,
            cn_direction(alpha.signal.direction)
        );
        if self
            .pending_alpha_paper_settlements
            .iter()
            .any(|sample| sample.signal_id == signal_id)
        {
            return;
        }
        let liquidity_generated_at = decision
            .liquidity_context
            .as_ref()
            .map(|snapshot| snapshot.generated_at);
        let liquidity_age_ms_at_signal = liquidity_generated_at
            .map(|generated_at| (Utc::now() - generated_at).num_milliseconds().max(0));
        let liquidity_confirmed = alpha
            .liquidity
            .as_ref()
            .map(|liquidity| liquidity.confirmed)
            .unwrap_or(false);
        let liquidity_blockers = alpha
            .liquidity
            .as_ref()
            .map(|liquidity| join_text(&liquidity.blockers))
            .unwrap_or_default();
        let decision_reasons = join_text(&decision.reasons);
        let signal_reasons = join_text(&alpha.signal.reasons);
        let alpha_blockers = join_text(&alpha.blockers);
        let entry_reason = alpha_entry_reason(alpha, &decision_reasons, &liquidity_blockers);
        let features = &decision.features;
        let liquidity_summary = decision
            .liquidity_context
            .as_ref()
            .map(format_alpha_paper_liquidity_summary)
            .unwrap_or_else(|| "no_liquidity_snapshot".to_string());
        let compact_csv = env_flag_enabled("ALPHA_PAPER_COMPACT_CSV");
        let liquidity_snapshot_json = if compact_csv {
            String::new()
        } else {
            decision
                .liquidity_context
                .as_ref()
                .map(to_json_string)
                .unwrap_or_default()
        };
        self.pending_alpha_paper_settlements
            .push(PendingAlphaPaperSettlement {
                signal_id,
                signal_ts,
                settle_due_ts: signal_ts + (max_hold_minutes as i64 * 60_000),
                alpha_label: alpha.signal.rule_label.clone(),
                direction: alpha.signal.direction,
                grade: alpha.signal.expectancy_grade,
                score: alpha.signal.score,
                expectancy_r: alpha.signal.expectancy_r,
                win_rate: alpha.signal.win_rate,
                risk_bps: alpha.signal.risk_bps,
                payout_r: alpha.signal.payout_r,
                max_hold_minutes,
                entry_price,
                scan_minute: decision.scan_minute,
                kline_ts: decision.features.ts,
                liquidity_generated_at,
                liquidity_age_ms_at_signal,
                period: "10m".to_string(),
                entry_reason,
                decision_reasons,
                signal_reasons,
                alpha_blockers,
                liquidity_confirmed,
                liquidity_blockers,
                data_health: format!("{:?}", decision.data_health),
                kline_structure: format!(
                    "{:?}:{:?}",
                    features.kline_structure.bias, features.kline_structure.setup
                ),
                kline_quality_score: features.kline_structure.quality_score,
                kline_position_in_range: features.kline_structure.position_in_range,
                supertrend_1m: format_supertrend_summary(&features.supertrend_1m),
                supertrend_5m: format_supertrend_summary(&features.supertrend_5m),
                pullback_summary: format_pullback_summary(&features.pullback),
                liquidity_summary,
                feature_snapshot_json: if compact_csv {
                    String::new()
                } else {
                    to_json_string(features)
                },
                alpha_candidates_json: if compact_csv {
                    String::new()
                } else {
                    to_json_string(&decision.alpha_candidates)
                },
                liquidity_snapshot_json,
            });
        if self.quiet_startup {
            println!(
                "[纸面登记] {} {} | 入场={:.2} | 结算={}分钟后 | CSV={}",
                alpha.signal.rule_label,
                cn_direction(alpha.signal.direction),
                entry_price,
                max_hold_minutes,
                self.config.alert.alpha_paper_settlement_csv_path
            );
        }
    }

    fn settle_due_alpha_paper_samples(&mut self) -> anyhow::Result<()> {
        if self.pending_alpha_paper_settlements.is_empty() {
            return Ok(());
        }
        let now_ts = self.live_window.price_last_update.timestamp_millis();
        let settle_price = self.live_window.current_price;
        if settle_price <= 0.0 {
            return Ok(());
        }

        let mut pending = Vec::with_capacity(self.pending_alpha_paper_settlements.len());
        let mut settled = Vec::new();
        for sample in self.pending_alpha_paper_settlements.drain(..) {
            if now_ts >= sample.settle_due_ts {
                settled.push(sample);
            } else {
                pending.push(sample);
            }
        }
        self.pending_alpha_paper_settlements = pending;

        for sample in settled {
            let outcome = alpha_paper_outcome(sample.direction, sample.entry_price, settle_price);
            self.alpha_paper_settled += 1;
            if outcome.win {
                self.alpha_paper_wins += 1;
            }
            let cumulative_win_rate = if self.alpha_paper_settled == 0 {
                0.0
            } else {
                self.alpha_paper_wins as f64 / self.alpha_paper_settled as f64
            };
            let row = AlphaPaperSettlementCsvRow {
                signal_time: format_local_time_ms(sample.signal_ts),
                settle_time: format_local_time(self.live_window.price_last_update),
                alpha: sample.alpha_label.clone(),
                direction: cn_direction(sample.direction).to_string(),
                grade: sample.grade.label().to_string(),
                score: sample.score,
                entry_price: sample.entry_price,
                settle_price,
                return_bps: outcome.return_bps,
                outcome: outcome.label.to_string(),
                win: outcome.win,
                scan_minute: sample.scan_minute,
                expectancy_r: sample.expectancy_r,
                win_rate_at_signal: sample.win_rate,
                risk_bps: sample.risk_bps,
                payout_r: sample.payout_r,
                max_hold_minutes: sample.max_hold_minutes,
                kline_time: format_local_time_ms(sample.kline_ts),
                liquidity_time: sample
                    .liquidity_generated_at
                    .map(format_local_time)
                    .unwrap_or_else(|| "-".to_string()),
                liquidity_age_ms_at_signal: sample.liquidity_age_ms_at_signal,
                period: sample.period.clone(),
                period_start_time: format_local_time_ms(sample.signal_ts),
                period_end_time: format_local_time_ms(sample.settle_due_ts),
                entry_reason: sample.entry_reason.clone(),
                decision_reasons: sample.decision_reasons.clone(),
                signal_reasons: sample.signal_reasons.clone(),
                alpha_blockers: sample.alpha_blockers.clone(),
                liquidity_confirmed: sample.liquidity_confirmed,
                liquidity_blockers: sample.liquidity_blockers.clone(),
                data_health: sample.data_health.clone(),
                kline_structure: sample.kline_structure.clone(),
                kline_quality_score: sample.kline_quality_score,
                kline_position_in_range: sample.kline_position_in_range,
                supertrend_1m: sample.supertrend_1m.clone(),
                supertrend_5m: sample.supertrend_5m.clone(),
                pullback_summary: sample.pullback_summary.clone(),
                liquidity_summary: sample.liquidity_summary.clone(),
                feature_snapshot_json: sample.feature_snapshot_json.clone(),
                alpha_candidates_json: sample.alpha_candidates_json.clone(),
                liquidity_snapshot_json: sample.liquidity_snapshot_json.clone(),
                cumulative_samples: self.alpha_paper_settled,
                cumulative_wins: self.alpha_paper_wins,
                cumulative_win_rate,
            };
            append_alpha_paper_settlement_csv(
                PathBuf::from(&self.config.alert.alpha_paper_settlement_csv_path),
                &row,
            )?;
            if self.quiet_startup {
                println!(
                    "[纸面结算] {} {} | 入场={:.2} | 结算={:.2} | {} | 本轮收益={:+.2}bps | 累计={}/{} 胜率={:.1}%",
                    sample.alpha_label,
                    cn_direction(sample.direction),
                    sample.entry_price,
                    settle_price,
                    outcome.label,
                    outcome.return_bps,
                    self.alpha_paper_wins,
                    self.alpha_paper_settled,
                    cumulative_win_rate * 100.0
                );
            }
        }
        Ok(())
    }

    async fn maybe_scan(&mut self) -> anyhow::Result<()> {
        let now = self.live_window.last_update;
        let scan_minute = self.live_window.minute_in_window;
        let Some(key) = due_scan_key(&self.config, self.last_scan_key, now, scan_minute) else {
            self.refresh_realtime_price_from_liquidity().await;
            self.settle_due_alpha_paper_samples()?;
            if self.quiet_startup {
                println!(
                    "{}",
                    format_strategy_heartbeat_cn(
                        &self.config,
                        &self.live_window,
                        &self.health,
                        Utc::now(),
                        Some(&self.current_warmup_status()),
                    )
                );
            } else if !quiet_ticks_enabled() {
                println!(
                    "[tick] minute_in_window={} current_price={:.2} background_window_minutes={:?}",
                    scan_minute, self.live_window.current_price, self.config.scan_minutes
                );
            }
            return Ok(());
        };
        self.last_scan_key = Some(key);

        let warmup_status = self.current_warmup_status();
        self.health.warming_up = false;
        let health = data_health(&self.config, &self.health, now);
        let snapshot = build_feature_snapshot(
            &self.config,
            &self.futures_1m,
            &self.futures_5m,
            &self.spot_1m,
            &self.oi_points,
            &self.live_window,
        );
        let mut decision = evaluate_market(&self.config, snapshot, health, &self.live_window);
        append_warmup_progress_reason(&mut decision, Some(&warmup_status));
        self.attach_market_structure_context(&mut decision, health)
            .await;
        let decision = self.hysteresis.apply(decision);
        if should_write_decision_log(&self.config) {
            append_decision_log(
                PathBuf::from(&self.config.alert.decision_log_path),
                &decision,
            )?;
        }
        let should_emit_display =
            should_emit_realtime_display(&decision, &mut self.last_idle_display_minute);
        if should_emit_display {
            self.register_alpha_paper_sample(&decision);
        }
        let text = format_alert(&decision);
        if should_emit_display {
            if self.quiet_startup {
                println!("{}", format_scan_decision_cn(&decision));
            } else {
                info!("{text}");
            }
        }
        if !self.config.dry_run && should_emit_display {
            let token =
                std::env::var("TELEGRAM_BOT_TOKEN").context("missing TELEGRAM_BOT_TOKEN")?;
            let chat_id = std::env::var("TELEGRAM_CHAT_ID").context("missing TELEGRAM_CHAT_ID")?;
            send_telegram_message(&token, &chat_id, &text).await?;
        }
        if health != DataHealth::Ready {
            debug!("scan emitted with non-ready health: {:?}", health);
        }
        Ok(())
    }

    async fn refresh_realtime_price_from_liquidity(&mut self) {
        match self.liquidity_link.latest_snapshot().await {
            Ok(Some(snapshot)) => self.apply_realtime_price_from_liquidity(&snapshot),
            Ok(None) => {}
            Err(err) => debug!("failed to refresh realtime price from liquidity snapshot: {err:#}"),
        }
    }

    async fn attach_market_structure_context(
        &mut self,
        decision: &mut crate::types::MarketDecision,
        health: DataHealth,
    ) {
        if decision
            .alpha_candidates
            .iter()
            .all(|candidate| !candidate.matched)
        {
            decision.market_structure_context = None;
            decision.liquidity_context = None;
            return;
        }
        let wait_result = match wait_for_high_confidence_snapshot(
            &self.config,
            health,
            Duration::from_secs(5),
            Duration::from_millis(100),
            || self.liquidity_link.latest_snapshot(),
        )
        .await
        {
            Ok(result) => result,
            Err(err) => {
                warn!("liquidity snapshot link unavailable: {err:#}");
                mark_waiting_for_high_confidence(decision);
                let diagnostics = liquidity_readiness_diagnostics_with_decision(
                    liquidity_readiness_diagnostics(
                        &self.config,
                        health,
                        Duration::ZERO,
                        0,
                        None,
                        Some(format!("liquidity_link_error:{}", concise_error(&err))),
                    ),
                    decision,
                );
                if let Err(log_err) =
                    append_liquidity_readiness_log_if_enabled(&self.config, &diagnostics)
                {
                    warn!("failed to append liquidity readiness log: {log_err:#}");
                }
                return;
            }
        };
        let mut diagnostics = wait_result.diagnostics;
        let liquidity_snapshot = match wait_result.snapshot {
            Some(snapshot) => snapshot,
            None => {
                if apply_realtime_fallback_snapshot_to_decision(
                    &self.config,
                    &self.live_window,
                    decision,
                    health,
                    wait_result.last_snapshot.clone(),
                ) {
                    diagnostics =
                        liquidity_readiness_diagnostics_with_decision(diagnostics, decision);
                    if let Err(err) =
                        append_liquidity_readiness_log_if_enabled(&self.config, &diagnostics)
                    {
                        warn!("failed to append liquidity readiness log: {err:#}");
                    }
                    return;
                }
                mark_waiting_for_high_confidence(decision);
                decision.liquidity_context = wait_result.last_snapshot;
                diagnostics = liquidity_readiness_diagnostics_with_decision(diagnostics, decision);
                if let Err(err) =
                    append_liquidity_readiness_log_if_enabled(&self.config, &diagnostics)
                {
                    warn!("failed to append liquidity readiness log: {err:#}");
                }
                return;
            }
        };
        self.apply_realtime_price_from_liquidity(&liquidity_snapshot);
        apply_liquidity_snapshot_to_decision(
            &self.config,
            &self.live_window,
            decision,
            health,
            liquidity_snapshot,
        );
        diagnostics = liquidity_readiness_diagnostics_with_decision(diagnostics, decision);
        if let Err(err) = append_liquidity_readiness_log_if_enabled(&self.config, &diagnostics) {
            warn!("failed to append liquidity readiness log: {err:#}");
        }
    }

    fn current_warmup_status(&self) -> WarmupStatus {
        WarmupStatus::from_lengths(&self.config, self.futures_1m.len(), self.spot_1m.len())
    }
}

fn spawn_liquidity_event_stream(
    endpoint: String,
    sender: mpsc::Sender<RealtimeLiquidityUpdate>,
    quiet_startup: bool,
) {
    tokio::spawn(async move {
        loop {
            if let Err(err) = run_liquidity_event_stream_once(&endpoint, &sender).await {
                if quiet_startup {
                    println!("[盘口事件] 事件流中断：{err:#}；1秒后重连");
                } else {
                    warn!("liquidity event stream disconnected: {err:#}; reconnecting in 1s");
                }
                sleep(Duration::from_secs(1)).await;
            }
        }
    });
}

async fn run_liquidity_event_stream_once(
    endpoint: &str,
    sender: &mpsc::Sender<RealtimeLiquidityUpdate>,
) -> anyhow::Result<()> {
    let client = reqwest::Client::new();
    let mut response = client.get(endpoint).send().await?.error_for_status()?;
    let mut buffer = String::new();
    while let Some(chunk) = response.chunk().await? {
        let text = std::str::from_utf8(&chunk).context("invalid liquidity event utf8")?;
        buffer.push_str(text);
        while let Some(newline_index) = buffer.find('\n') {
            let line: String = buffer.drain(..=newline_index).collect();
            let line = line.trim();
            if line.is_empty() {
                continue;
            }
            let event: LiquidityApiEventV1 = serde_json::from_str(line)
                .with_context(|| "failed to parse liquidity event line")?;
            if let Some(update) = realtime_update_from_liquidity_event(event) {
                if sender.send(update).await.is_err() {
                    return Ok(());
                }
            }
        }
    }
    Ok(())
}

fn realtime_update_from_liquidity_event(
    event: LiquidityApiEventV1,
) -> Option<RealtimeLiquidityUpdate> {
    let LiquidityApiEventPayloadV1::SnapshotUpdated { snapshot } = event.payload else {
        return None;
    };
    Some(RealtimeLiquidityUpdate {
        price: snapshot.liquidity_map.current_price,
        price_source: snapshot.liquidity_map.current_price_source,
        generated_at: event.generated_at,
    })
}

fn push_unique(items: &mut Vec<String>, value: String) {
    if !items.iter().any(|item| item == &value) {
        items.push(value);
    }
}

fn stale_liquidity_confirmation_blocker(generated_at: DateTime<Utc>) -> Option<String> {
    let age_ms = (Utc::now() - generated_at).num_milliseconds().max(0);
    if age_ms > MAX_ALPHA_LIQUIDITY_AGE.as_millis() as i64 {
        Some(format!(
            "盘口age={} > 2s，禁止盘口确认",
            format_age_ms(age_ms)
        ))
    } else {
        None
    }
}

fn alpha_registration_freshness_blockers(live_window: &LiveWindowState) -> Vec<String> {
    let now = Utc::now();
    let mut blockers = Vec::new();
    let price_age_ms = (now - live_window.price_last_update)
        .num_milliseconds()
        .max(0);
    if price_age_ms > MAX_ALPHA_PRICE_AGE.as_millis() as i64 {
        blockers.push(format!(
            "价格age={} > 2s，跳过Alpha登记",
            format_age_ms(price_age_ms)
        ));
    }
    match live_window.liquidity_last_update {
        Some(updated_at) => {
            let liquidity_age_ms = (now - updated_at).num_milliseconds().max(0);
            if liquidity_age_ms > MAX_ALPHA_LIQUIDITY_AGE.as_millis() as i64 {
                blockers.push(format!(
                    "盘口age={} > 2s，跳过Alpha登记",
                    format_age_ms(liquidity_age_ms)
                ));
            }
        }
        None => blockers.push("盘口age=无，跳过Alpha登记".to_string()),
    }
    blockers
}

fn alpha_paper_registration_blockers(
    decision: &MarketDecision,
    live_window: &LiveWindowState,
) -> Vec<String> {
    let mut blockers = alpha_registration_freshness_blockers(live_window);
    let Some(alpha) = decision.alpha_decision.as_ref() else {
        blockers.push("Alpha未命中，跳过纸面登记".to_string());
        return blockers;
    };
    let liquidity_confirmed = alpha
        .liquidity
        .as_ref()
        .map(|liquidity| liquidity.confirmed)
        .unwrap_or(false);
    if !liquidity_confirmed {
        blockers.push("盘口确认未通过，跳过纸面登记".to_string());
    }
    if let Some(position) = decision.features.kline_structure.position_in_range {
        match alpha.signal.direction {
            MarketDirection::Long if position > 1.0 => blockers.push(format!(
                "多头已在35K区间上沿外(position={position:.2})，禁止追高登记"
            )),
            MarketDirection::Short if position < 0.0 => blockers.push(format!(
                "空头已在35K区间下沿外(position={position:.2})，禁止追空登记"
            )),
            _ => {}
        }
    }
    blockers
}

fn spawn_open_interest_refresh(
    rest: BinanceRestClient,
    symbol: String,
    request_timeout: Duration,
    retry_delays: Vec<Duration>,
    sender: mpsc::Sender<OiRefreshOutcome>,
) {
    tokio::spawn(async move {
        let outcome = fetch_open_interest_with_retries(request_timeout, &retry_delays, || {
            let rest = rest.clone();
            let symbol = symbol.clone();
            async move { rest.fetch_open_interest(&symbol).await }
        })
        .await;
        let _ = sender.send(outcome).await;
    });
}

async fn fetch_open_interest_with_retries<F, Fut>(
    request_timeout: Duration,
    retry_delays: &[Duration],
    mut fetch: F,
) -> OiRefreshOutcome
where
    F: FnMut() -> Fut + Send,
    Fut: Future<Output = anyhow::Result<OiPoint>> + Send,
{
    let mut last_error = "unknown open interest refresh error".to_string();
    let max_attempts = retry_delays.len() + 1;

    for attempt_index in 0..max_attempts {
        let attempts = attempt_index + 1;
        match timeout(request_timeout, fetch()).await {
            Ok(Ok(point)) => {
                return OiRefreshOutcome {
                    point: Some(point),
                    error: None,
                    attempts,
                };
            }
            Ok(Err(err)) => last_error = format!("{err:#}"),
            Err(_) => {
                last_error = format!(
                    "open interest request timed out after {}ms",
                    request_timeout.as_millis()
                );
            }
        }

        if let Some(delay) = retry_delays.get(attempt_index) {
            sleep(*delay).await;
        }
    }

    OiRefreshOutcome {
        point: None,
        error: Some(last_error),
        attempts: max_attempts,
    }
}

fn oi_refresh_timeout(config: &Config) -> Duration {
    Duration::from_millis(config.oi.refresh_timeout_ms)
}

fn oi_refresh_retry_delays(config: &Config) -> Vec<Duration> {
    config
        .oi
        .refresh_retry_delays_ms
        .iter()
        .copied()
        .map(Duration::from_millis)
        .collect()
}

fn format_oi_age(last_update: Option<DateTime<Utc>>, now: DateTime<Utc>) -> String {
    last_update
        .map(|ts| format!("{}s", (now - ts).num_seconds().max(0)))
        .unwrap_or_else(|| "unknown".to_string())
}

fn update_live_window_realtime_price(
    live_window: &mut LiveWindowState,
    snapshot: &crate::liquidity::service::contracts::LiquidityApiSnapshotV1,
) {
    let price = snapshot.snapshot.liquidity_map.current_price;
    let price_source = snapshot.snapshot.liquidity_map.current_price_source;
    update_live_window_realtime_price_from_parts(
        live_window,
        price,
        price_source,
        snapshot.generated_at,
    );
}

fn update_live_window_realtime_price_from_parts(
    live_window: &mut LiveWindowState,
    price: f64,
    price_source: CurrentPriceSource,
    generated_at: DateTime<Utc>,
) {
    if price <= 0.0 {
        live_window.liquidity_last_update = Some(generated_at);
        return;
    }
    let previous_price = live_window.current_price;
    live_window.current_price = price;
    live_window.price_last_update = generated_at;
    live_window.price_source = price_source;
    live_window.liquidity_last_update = Some(generated_at);
    live_window.window_ret = if live_window.window_open.abs() <= f64::EPSILON {
        0.0
    } else {
        price / live_window.window_open - 1.0
    };
    if (previous_price < live_window.window_open && price >= live_window.window_open)
        || (previous_price > live_window.window_open && price <= live_window.window_open)
    {
        live_window.window_cross_count += 1;
    }
}

fn apply_realtime_fallback_snapshot_to_decision(
    config: &Config,
    live_window: &LiveWindowState,
    decision: &mut MarketDecision,
    health: DataHealth,
    snapshot: Option<crate::liquidity::service::contracts::LiquidityApiSnapshotV1>,
) -> bool {
    let Some(snapshot) = snapshot else {
        return false;
    };
    apply_alpha_snapshot_to_decision(config, live_window, decision, health, snapshot)
}

fn apply_liquidity_snapshot_to_decision(
    config: &Config,
    live_window: &LiveWindowState,
    decision: &mut MarketDecision,
    health: DataHealth,
    liquidity_snapshot: crate::liquidity::service::contracts::LiquidityApiSnapshotV1,
) {
    if apply_alpha_snapshot_to_decision(
        config,
        live_window,
        decision,
        health,
        liquidity_snapshot.clone(),
    ) {
        return;
    }
    decision.market_structure_context = None;
    decision.liquidity_context = Some(liquidity_snapshot);
}

fn apply_alpha_snapshot_to_decision(
    config: &Config,
    live_window: &LiveWindowState,
    decision: &mut MarketDecision,
    health: DataHealth,
    liquidity_snapshot: crate::liquidity::service::contracts::LiquidityApiSnapshotV1,
) -> bool {
    if decision
        .alpha_candidates
        .iter()
        .all(|candidate| !candidate.matched)
    {
        return false;
    }
    let current_price = liquidity_snapshot.snapshot.liquidity_map.current_price;
    let current_price = if current_price > 0.0 {
        current_price
    } else {
        live_window.current_price
    };
    let Some(alpha) = select_best_alpha_decision(
        &decision.alpha_candidates,
        &liquidity_snapshot,
        current_price,
        health == DataHealth::Ready,
    ) else {
        return false;
    };
    let mut alpha = alpha;
    if let Some(reason) = stale_liquidity_confirmation_blocker(liquidity_snapshot.generated_at) {
        alpha.execution_allowed = false;
        push_unique(&mut alpha.blockers, reason.clone());
        if let Some(liquidity) = alpha.liquidity.as_mut() {
            liquidity.confirmed = false;
            push_unique(&mut liquidity.blockers, reason);
        }
    }
    decision.alpha_decision = Some(alpha);
    decision.liquidity_context = Some(liquidity_snapshot);
    decision.market_structure_context = None;
    decision.advice = MarketAdvice::NoTrade;
    if matches!(decision.severity, AlertSeverity::Info) {
        decision.severity = AlertSeverity::Warning;
    }
    let reason = "alpha shadow matched；新策略观察模式，不接真实开仓".to_string();
    if !decision.reasons.iter().any(|existing| existing == &reason) {
        decision.reasons.push(reason);
    }
    if should_write_alpha_shadow_log(config) {
        if let Err(err) =
            append_alpha_shadow_log(PathBuf::from(&config.alert.alpha_shadow_log_path), decision)
        {
            warn!("failed to append alpha shadow log: {err:#}");
        }
    }
    true
}

#[derive(Debug, Serialize)]
struct AlphaShadowLogRecord<'a> {
    ts: i64,
    scan_minute: u32,
    data_health: DataHealth,
    grade: crate::types::MarketGrade,
    score: u32,
    alpha: &'a AlphaDecision,
}

fn append_alpha_shadow_log(path: PathBuf, decision: &MarketDecision) -> anyhow::Result<()> {
    let Some(alpha) = decision.alpha_decision.as_ref() else {
        return Ok(());
    };
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("failed to create {}", parent.display()))?;
    }
    let record = AlphaShadowLogRecord {
        ts: decision.ts,
        scan_minute: decision.scan_minute,
        data_health: decision.data_health,
        grade: decision.grade,
        score: decision.score,
        alpha,
    };
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .with_context(|| format!("failed to open {}", path.display()))?;
    let line = serde_json::to_string(&record)?;
    writeln!(file, "{line}")?;
    Ok(())
}

#[derive(Debug, Clone, PartialEq)]
struct AlphaPaperOutcome {
    label: &'static str,
    win: bool,
    return_bps: f64,
}

#[derive(Debug, Clone)]
struct AlphaPaperSettlementCsvRow {
    signal_time: String,
    settle_time: String,
    alpha: String,
    direction: String,
    grade: String,
    score: u32,
    entry_price: f64,
    settle_price: f64,
    return_bps: f64,
    outcome: String,
    win: bool,
    scan_minute: u32,
    expectancy_r: f64,
    win_rate_at_signal: f64,
    risk_bps: f64,
    payout_r: f64,
    max_hold_minutes: usize,
    kline_time: String,
    liquidity_time: String,
    liquidity_age_ms_at_signal: Option<i64>,
    period: String,
    period_start_time: String,
    period_end_time: String,
    entry_reason: String,
    decision_reasons: String,
    signal_reasons: String,
    alpha_blockers: String,
    liquidity_confirmed: bool,
    liquidity_blockers: String,
    data_health: String,
    kline_structure: String,
    kline_quality_score: u32,
    kline_position_in_range: Option<f64>,
    supertrend_1m: String,
    supertrend_5m: String,
    pullback_summary: String,
    liquidity_summary: String,
    feature_snapshot_json: String,
    alpha_candidates_json: String,
    liquidity_snapshot_json: String,
    cumulative_samples: usize,
    cumulative_wins: usize,
    cumulative_win_rate: f64,
}

fn alpha_paper_outcome(
    direction: MarketDirection,
    entry_price: f64,
    settle_price: f64,
) -> AlphaPaperOutcome {
    let raw_return = if entry_price.abs() <= f64::EPSILON {
        0.0
    } else {
        settle_price / entry_price - 1.0
    };
    let directional_return = match direction {
        MarketDirection::Long => raw_return,
        MarketDirection::Short => -raw_return,
        MarketDirection::Range => 0.0,
    };
    let return_bps = directional_return * 10_000.0;
    if return_bps > 0.0 {
        AlphaPaperOutcome {
            label: "WIN",
            win: true,
            return_bps,
        }
    } else if return_bps < 0.0 {
        AlphaPaperOutcome {
            label: "LOSS",
            win: false,
            return_bps,
        }
    } else {
        AlphaPaperOutcome {
            label: "FLAT",
            win: false,
            return_bps,
        }
    }
}

fn append_alpha_paper_settlement_csv(
    path: PathBuf,
    row: &AlphaPaperSettlementCsvRow,
) -> anyhow::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("failed to create {}", parent.display()))?;
    }
    ensure_alpha_paper_csv_schema(&path)?;
    let needs_header = path.metadata().map(|meta| meta.len() == 0).unwrap_or(true);
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .with_context(|| format!("failed to open {}", path.display()))?;
    if needs_header {
        writeln!(file, "{ALPHA_PAPER_CSV_HEADER}")?;
    }
    let fields = vec![
        row.signal_time.clone(),
        row.settle_time.clone(),
        row.alpha.clone(),
        row.direction.clone(),
        row.grade.clone(),
        row.score.to_string(),
        format!("{:.2}", row.entry_price),
        format!("{:.2}", row.settle_price),
        format!("{:.4}", row.return_bps),
        row.outcome.clone(),
        row.win.to_string(),
        row.scan_minute.to_string(),
        format!("{:.6}", row.expectancy_r),
        format!("{:.6}", row.win_rate_at_signal),
        format!("{:.2}", row.risk_bps),
        format!("{:.2}", row.payout_r),
        row.max_hold_minutes.to_string(),
        row.kline_time.clone(),
        row.liquidity_time.clone(),
        row.liquidity_age_ms_at_signal
            .map(|age| age.to_string())
            .unwrap_or_default(),
        row.period.clone(),
        row.period_start_time.clone(),
        row.period_end_time.clone(),
        row.entry_reason.clone(),
        row.decision_reasons.clone(),
        row.signal_reasons.clone(),
        row.alpha_blockers.clone(),
        row.liquidity_confirmed.to_string(),
        row.liquidity_blockers.clone(),
        row.data_health.clone(),
        row.kline_structure.clone(),
        row.kline_quality_score.to_string(),
        row.kline_position_in_range
            .map(|value| format!("{value:.6}"))
            .unwrap_or_default(),
        row.supertrend_1m.clone(),
        row.supertrend_5m.clone(),
        row.pullback_summary.clone(),
        row.liquidity_summary.clone(),
        row.feature_snapshot_json.clone(),
        row.alpha_candidates_json.clone(),
        row.liquidity_snapshot_json.clone(),
        row.cumulative_samples.to_string(),
        row.cumulative_wins.to_string(),
        format!("{:.6}", row.cumulative_win_rate),
    ];
    writeln!(
        file,
        "{}",
        fields
            .iter()
            .map(|field| csv_escape(field))
            .collect::<Vec<_>>()
            .join(",")
    )?;
    Ok(())
}

const ALPHA_PAPER_CSV_HEADER: &str = "signal_time,settle_time,alpha,direction,grade,score,entry_price,settle_price,return_bps,outcome,win,scan_minute,expectancy_r,win_rate_at_signal,risk_bps,payout_r,max_hold_minutes,kline_time,liquidity_time,liquidity_age_ms_at_signal,period,period_start_time,period_end_time,entry_reason,decision_reasons,signal_reasons,alpha_blockers,liquidity_confirmed,liquidity_blockers,data_health,kline_structure,kline_quality_score,kline_position_in_range,supertrend_1m,supertrend_5m,pullback_summary,liquidity_summary,feature_snapshot_json,alpha_candidates_json,liquidity_snapshot_json,cumulative_samples,cumulative_wins,cumulative_win_rate";

fn ensure_alpha_paper_csv_schema(path: &PathBuf) -> anyhow::Result<()> {
    if !path.exists() || path.metadata().map(|meta| meta.len() == 0).unwrap_or(true) {
        return Ok(());
    }
    let file = File::open(path).with_context(|| format!("failed to open {}", path.display()))?;
    let mut reader = BufReader::new(file);
    let mut first_line = String::new();
    reader.read_line(&mut first_line)?;
    let first_line = first_line.trim_end_matches(['\r', '\n']);
    if first_line == ALPHA_PAPER_CSV_HEADER {
        return Ok(());
    }

    let legacy_path =
        path.with_extension(format!("legacy.{}.csv", Utc::now().format("%Y%m%d%H%M%S")));
    std::fs::rename(path, &legacy_path).with_context(|| {
        format!(
            "failed to rotate incompatible alpha paper csv {} to {}",
            path.display(),
            legacy_path.display()
        )
    })?;
    warn!(
        "rotated incompatible alpha paper csv to {} before writing detailed schema",
        legacy_path.display()
    );
    Ok(())
}

fn csv_escape(value: &str) -> String {
    if value.contains(',') || value.contains('"') || value.contains('\n') {
        format!("\"{}\"", value.replace('"', "\"\""))
    } else {
        value.to_string()
    }
}

fn join_text(values: &[String]) -> String {
    if values.is_empty() {
        "-".to_string()
    } else {
        values.join(" | ")
    }
}

fn to_json_string<T: Serialize + ?Sized>(value: &T) -> String {
    serde_json::to_string(value)
        .unwrap_or_else(|err| format!("{{\"serialization_error\":\"{err}\"}}"))
}

fn env_flag_enabled(name: &str) -> bool {
    std::env::var(name)
        .map(|value| {
            matches!(
                value.trim().to_ascii_lowercase().as_str(),
                "1" | "true" | "yes" | "on"
            )
        })
        .unwrap_or(false)
}

fn should_write_decision_log(config: &Config) -> bool {
    !env_flag_enabled("DISABLE_DECISION_LOG") && !config.alert.decision_log_path.trim().is_empty()
}

fn should_write_liquidity_readiness_log(config: &Config) -> bool {
    !env_flag_enabled("DISABLE_LIQUIDITY_READINESS_LOG")
        && !config.alert.liquidity_readiness_log_path.trim().is_empty()
}

fn should_write_alpha_shadow_log(config: &Config) -> bool {
    !env_flag_enabled("DISABLE_ALPHA_SHADOW_LOG")
        && !config.alert.alpha_shadow_log_path.trim().is_empty()
}

fn append_liquidity_readiness_log_if_enabled(
    config: &Config,
    diagnostics: &LiquidityReadinessDiagnostics,
) -> anyhow::Result<()> {
    if should_write_liquidity_readiness_log(config) {
        append_liquidity_readiness_log(
            PathBuf::from(&config.alert.liquidity_readiness_log_path),
            diagnostics,
        )?;
    }
    Ok(())
}

fn alpha_entry_reason(
    alpha: &AlphaDecision,
    decision_reasons: &str,
    liquidity_blockers: &str,
) -> String {
    let mut parts = vec![
        format!("strategy={}", alpha.signal.rule_label),
        format!("direction={}", cn_direction(alpha.signal.direction)),
        format!("expectancy={:+.3}R", alpha.signal.expectancy_r),
        format!("win_rate={:.1}%", alpha.signal.win_rate * 100.0),
    ];
    if !alpha.signal.reasons.is_empty() {
        parts.push(format!(
            "signal_reasons={}",
            join_text(&alpha.signal.reasons)
        ));
    }
    if let Some(liquidity) = alpha.liquidity.as_ref() {
        parts.push(format!(
            "liquidity_score={}; liquidity_confirmed={}",
            liquidity.score, liquidity.confirmed
        ));
        if !liquidity.notes.is_empty() {
            parts.push(format!("liquidity_notes={}", join_text(&liquidity.notes)));
        }
    }
    if decision_reasons != "-" {
        parts.push(format!("decision_reasons={decision_reasons}"));
    }
    if liquidity_blockers != "-" {
        parts.push(format!("liquidity_blockers={liquidity_blockers}"));
    }
    parts.join("; ")
}

fn format_supertrend_summary(snapshot: &crate::types::SupertrendSnapshot) -> String {
    format!(
        "{:?} ready={} line={} dist_bps={} flip_age={}",
        snapshot.direction,
        snapshot.ready,
        optional_f64_label(snapshot.line),
        optional_f64_label(snapshot.distance_bps),
        snapshot
            .flip_age
            .map(|age| age.to_string())
            .unwrap_or_else(|| "-".to_string())
    )
}

fn format_pullback_summary(snapshot: &crate::types::PullbackSnapshot) -> String {
    format!(
        "ready={} ema_stack={:?} depth_bps={} touchEMA25={} touchST={} reclaimEMA7={} confirmBars={}",
        snapshot.ready,
        snapshot.ema_stack_direction,
        optional_f64_label(snapshot.depth_bps),
        snapshot.touched_ema25,
        snapshot.touched_supertrend,
        snapshot.reclaimed_ema7,
        snapshot.confirmation_bars_after_touch
    )
}

fn optional_f64_label(value: Option<f64>) -> String {
    value
        .map(|value| format!("{value:.4}"))
        .unwrap_or_else(|| "-".to_string())
}

fn format_alpha_paper_liquidity_summary(
    snapshot: &crate::liquidity::service::contracts::LiquidityApiSnapshotV1,
) -> String {
    let payload = &snapshot.snapshot;
    let monitor = payload
        .liquidity_map
        .monitor
        .as_ref()
        .or(payload.monitor.as_ref());
    let cvd = monitor
        .and_then(|monitor| monitor.trade_flow.as_ref())
        .map(|flow| format!("{:?}", flow.cvd_trend))
        .unwrap_or_else(|| "-".to_string());
    let depth = monitor
        .map(|monitor| format!("{:?}", monitor.depth_pressure))
        .unwrap_or_else(|| "-".to_string());
    format!(
        "generated_at={} price={:.2} conf={:?} exec={} latency_exec={} cvd={} depth={} max_latency_ms={} orderbook_age_ms={}",
        format_local_time(snapshot.generated_at),
        payload.liquidity_map.current_price,
        payload.data_confidence,
        payload.is_execution_grade,
        payload.latency.is_execution_grade,
        cvd,
        depth,
        optional_i64_label(payload.latency.max_total_latency_ms),
        optional_i64_label(payload.latency.max_orderbook_age_ms)
    )
}

fn optional_i64_label(value: Option<i64>) -> String {
    value
        .map(|value| value.to_string())
        .unwrap_or_else(|| "-".to_string())
}

#[cfg(test)]
#[allow(dead_code)]
fn apply_candidate_liquidity_snapshot_to_decision(
    config: &Config,
    live_window: &LiveWindowState,
    decision: &mut MarketDecision,
    health: DataHealth,
    liquidity_snapshot: crate::liquidity::service::contracts::LiquidityApiSnapshotV1,
) -> bool {
    if health == DataHealth::Stale || !decision.grade.shows_key_levels() {
        return false;
    }

    let mut context = evaluate_market_structure(
        config,
        &decision.features,
        &liquidity_snapshot,
        live_window,
        health,
        decision.direction,
    );
    if context.trigger_level.is_none() {
        return false;
    }

    context.safety_buffer_grade = crate::market_structure::SafetyBufferGrade::C;
    context.execution_allowed = false;
    if !context.liquidity_reason.contains("候选位置") {
        context.liquidity_reason = format!(
            "候选位置：{}；当前盘口未达执行级新鲜确认，只生成计划，禁止开仓",
            context.liquidity_reason
        );
    }
    if health != DataHealth::Ready && !context.liquidity_reason.contains("策略数据未就绪") {
        context.liquidity_reason = format!(
            "候选位置：策略数据未就绪；{}；只生成参考位置，禁止开仓",
            context.liquidity_reason.trim_start_matches("候选位置：")
        );
    }

    decision.advice = MarketAdvice::NoTrade;
    if matches!(decision.severity, AlertSeverity::Info) {
        decision.severity = AlertSeverity::Warning;
    }
    decision
        .reasons
        .retain(|reason| !reason.contains("高可信盘口未就绪"));
    decision
        .reasons
        .retain(|reason| !is_strategy_data_wait_reason(reason));
    let reason = if health == DataHealth::Ready {
        "高可信执行确认未就绪，候选位置已生成；等待 HIGH + execution-grade 再允许开仓"
    } else {
        "策略数据未就绪，候选位置已生成；等待策略数据 Ready 后再允许开仓"
    }
    .to_string();
    if !decision.reasons.iter().any(|existing| existing == &reason) {
        decision.reasons.push(reason);
    }
    append_missing_data_reason(config, health, decision, Some(&liquidity_snapshot));
    decision.market_structure_context = Some(context);
    decision.liquidity_context = Some(liquidity_snapshot);
    true
}

#[cfg(test)]
#[allow(dead_code)]
fn enforce_grade_and_kline_execution_gates(
    decision: &mut MarketDecision,
    context: &mut crate::market_structure::MarketStructureContext,
) {
    if decision.grade == crate::types::MarketGrade::B {
        context.execution_allowed = false;
        if !context.liquidity_reason.contains("B级仅候选") {
            context
                .liquidity_reason
                .push_str("；B级仅候选，A-以上才允许执行");
        }
        let reason = "B级仅候选，A-以上才允许执行".to_string();
        if !decision.reasons.iter().any(|existing| existing == &reason) {
            decision.reasons.push(reason);
        }
        return;
    }

    if !decision.grade.is_a_tier() {
        return;
    }

    if market_structure_conflicts_with_35k(decision, context.setup_type) {
        context.execution_allowed = false;
        if !context.liquidity_reason.contains("35K结构冲突") {
            context.liquidity_reason.push_str("；35K结构冲突，禁止执行");
        }
        let reason = "35K结构冲突，禁止执行".to_string();
        if !decision.reasons.iter().any(|existing| existing == &reason) {
            decision.reasons.push(reason);
        }
        return;
    }
}

#[cfg(test)]
#[allow(dead_code)]
fn market_structure_conflicts_with_35k(
    decision: &MarketDecision,
    setup_type: crate::market_structure::SetupType,
) -> bool {
    use crate::market_structure::SetupType;
    use crate::types::{KlineStructureBias, MarketDirection};

    let structure_direction = match setup_type {
        SetupType::BreakoutRetestLong | SetupType::LowerSweepFailureLong => MarketDirection::Long,
        SetupType::BreakdownRetestShort | SetupType::UpperSweepFailureShort => {
            MarketDirection::Short
        }
        SetupType::None => MarketDirection::Range,
    };
    if structure_direction == MarketDirection::Range || !decision.features.kline_structure.ready {
        return false;
    }

    matches!(
        (decision.features.kline_structure.bias, structure_direction),
        (KlineStructureBias::Long, MarketDirection::Short)
            | (KlineStructureBias::Short, MarketDirection::Long)
    )
}

#[cfg(test)]
#[allow(dead_code)]
fn append_missing_data_reason(
    config: &Config,
    health: DataHealth,
    decision: &mut MarketDecision,
    snapshot: Option<&crate::liquidity::service::contracts::LiquidityApiSnapshotV1>,
) {
    let mut gaps = Vec::new();
    match health {
        DataHealth::Ready => {}
        DataHealth::WarmingUp => gaps.push("策略K线/现货确认预热".to_string()),
        DataHealth::Degraded => gaps.push("策略行情连接降级/重连中".to_string()),
        DataHealth::Stale => gaps.push("策略行情过期".to_string()),
    }

    let Some(snapshot) = snapshot else {
        gaps.push("盘口快照缺失".to_string());
        push_missing_data_reason(decision, gaps);
        return;
    };

    let missing_feeds = missing_liquidity_feeds(config, Some(snapshot));
    if !missing_feeds.is_empty() {
        gaps.push("策略缺盘口数据".to_string());
        gaps.push(format!("盘口缺{}", display_feed_list(&missing_feeds)));
    }
    if snapshot.snapshot.data_confidence != DataConfidence::High {
        gaps.push(format!(
            "盘口可信度={:?}",
            snapshot.snapshot.data_confidence
        ));
    }
    if snapshot.snapshot.orderbook_status != OrderBookStatus::Ready {
        gaps.push(format!(
            "订单簿状态={:?}",
            snapshot.snapshot.orderbook_status
        ));
    }
    if let Some(value) = snapshot.snapshot.latency.max_total_latency_ms {
        if value > config.liquidity.max_signal_latency_ms {
            gaps.push(format!(
                "盘口总延迟={}ms>{}ms",
                value, config.liquidity.max_signal_latency_ms
            ));
        }
    } else {
        gaps.push("盘口总延迟缺失".to_string());
    }
    if let Some(value) = snapshot.snapshot.latency.max_orderbook_age_ms {
        if value > config.liquidity.max_orderbook_age_ms {
            gaps.push(format!(
                "订单簿age={}ms>{}ms",
                value, config.liquidity.max_orderbook_age_ms
            ));
        }
    } else {
        gaps.push("订单簿age缺失".to_string());
    }

    push_missing_data_reason(decision, gaps);
}

fn append_warmup_progress_reason(decision: &mut MarketDecision, warmup: Option<&WarmupStatus>) {
    let Some(warmup) = warmup else {
        return;
    };
    if warmup.is_complete() {
        decision
            .reasons
            .retain(|reason| !reason.starts_with("样本提示："));
        return;
    }
    decision
        .reasons
        .retain(|reason| !reason.starts_with("样本提示："));
    decision.reasons.push(format!(
        "样本提示：{}；不阻断实时Alpha",
        warmup.progress_label().replace(", ", "，")
    ));
}

#[cfg(test)]
#[allow(dead_code)]
fn push_missing_data_reason(decision: &mut MarketDecision, mut gaps: Vec<String>) {
    gaps.sort();
    gaps.dedup();
    if gaps.is_empty() {
        return;
    }
    decision
        .reasons
        .retain(|reason| !reason.starts_with("缺失数据："));
    decision
        .reasons
        .push(format!("缺失数据：{}", gaps.join("；")));
}

#[cfg(test)]
#[allow(dead_code)]
fn display_feed_list(feeds: &[String]) -> String {
    feeds
        .iter()
        .map(|feed| match feed.as_str() {
            "depth" => "depth",
            "agg_trade" => "aggTrade",
            "book_ticker" => "bookTicker",
            other => other,
        })
        .collect::<Vec<_>>()
        .join("/")
}

fn liquidity_readiness_diagnostics_with_decision(
    mut diagnostics: LiquidityReadinessDiagnostics,
    decision: &MarketDecision,
) -> LiquidityReadinessDiagnostics {
    diagnostics.scan_minute = Some(decision.scan_minute);
    diagnostics.grade = Some(decision.grade);
    diagnostics.market_state = Some(decision.state);
    diagnostics.direction = Some(decision.direction);
    diagnostics.advice = Some(decision.advice);
    diagnostics.score = Some(decision.score);
    diagnostics.decision_reasons = decision.reasons.clone();
    diagnostics
}

#[derive(Debug, Clone)]
struct HighConfidenceWaitResult {
    snapshot: Option<crate::liquidity::service::contracts::LiquidityApiSnapshotV1>,
    last_snapshot: Option<crate::liquidity::service::contracts::LiquidityApiSnapshotV1>,
    diagnostics: LiquidityReadinessDiagnostics,
}

const LIQUIDITY_FETCH_TIMEOUT: Duration = Duration::from_millis(800);

async fn wait_for_high_confidence_snapshot<F, Fut>(
    config: &Config,
    health: DataHealth,
    max_wait: Duration,
    poll_interval: Duration,
    mut fetch: F,
) -> anyhow::Result<HighConfidenceWaitResult>
where
    F: FnMut() -> Fut,
    Fut: Future<
        Output = anyhow::Result<
            Option<crate::liquidity::service::contracts::LiquidityApiSnapshotV1>,
        >,
    >,
{
    let started = Instant::now();
    let mut poll_count = 0_u32;
    let mut last_snapshot = None;
    loop {
        let elapsed = started.elapsed();
        if elapsed >= max_wait {
            let diagnostics = liquidity_readiness_diagnostics(
                config,
                health,
                elapsed,
                poll_count,
                last_snapshot.as_ref(),
                None,
            );
            return Ok(HighConfidenceWaitResult {
                snapshot: None,
                last_snapshot,
                diagnostics,
            });
        }

        let fetch_timeout = LIQUIDITY_FETCH_TIMEOUT.min(max_wait.saturating_sub(elapsed));
        let fetch_result = timeout(fetch_timeout, fetch()).await;
        let maybe_snapshot = match fetch_result {
            Ok(result) => result?,
            Err(_) => {
                let waited = started.elapsed();
                let diagnostics = liquidity_readiness_diagnostics(
                    config,
                    health,
                    waited,
                    poll_count,
                    last_snapshot.as_ref(),
                    Some(format!(
                        "liquidity_fetch_timeout:{}ms",
                        fetch_timeout.as_millis()
                    )),
                );
                return Ok(HighConfidenceWaitResult {
                    snapshot: None,
                    last_snapshot,
                    diagnostics,
                });
            }
        };

        if let Some(snapshot) = maybe_snapshot {
            poll_count = poll_count.saturating_add(1);
            if high_confidence_liquidity_ready(config, &snapshot) {
                let diagnostics = liquidity_readiness_diagnostics(
                    config,
                    health,
                    started.elapsed(),
                    poll_count,
                    Some(&snapshot),
                    None,
                );
                return Ok(HighConfidenceWaitResult {
                    snapshot: Some(snapshot.clone()),
                    last_snapshot: Some(snapshot),
                    diagnostics,
                });
            }
            last_snapshot = Some(snapshot);
        }
        let elapsed = started.elapsed();
        if elapsed >= max_wait {
            let diagnostics = liquidity_readiness_diagnostics(
                config,
                health,
                elapsed,
                poll_count,
                last_snapshot.as_ref(),
                None,
            );
            return Ok(HighConfidenceWaitResult {
                snapshot: None,
                last_snapshot,
                diagnostics,
            });
        }
        let delay = poll_interval.min(max_wait.saturating_sub(elapsed));
        if delay.is_zero() {
            tokio::task::yield_now().await;
        } else {
            tokio::time::sleep(delay).await;
        }
    }
}

fn liquidity_readiness_diagnostics(
    config: &Config,
    health: DataHealth,
    waited: Duration,
    poll_count: u32,
    snapshot: Option<&crate::liquidity::service::contracts::LiquidityApiSnapshotV1>,
    extra_blocker: Option<String>,
) -> LiquidityReadinessDiagnostics {
    let high_confidence_ready =
        snapshot.is_some_and(|snapshot| high_confidence_liquidity_ready(config, snapshot));
    let mut blockers = liquidity_readiness_blockers(config, health, snapshot);
    if let Some(extra_blocker) = extra_blocker {
        blockers.push(extra_blocker);
    }
    blockers.sort();
    blockers.dedup();
    let latency = snapshot.map(|snapshot| &snapshot.snapshot.latency);
    let waited_ms = waited.as_millis().min(u128::from(u64::MAX)) as u64;
    LiquidityReadinessDiagnostics {
        checked_at: Utc::now(),
        high_confidence_ready,
        waited_ms,
        poll_count,
        scan_minute: None,
        grade: None,
        market_state: None,
        direction: None,
        advice: None,
        score: None,
        decision_reasons: Vec::new(),
        snapshot_seen: snapshot.is_some(),
        blockers,
        data_health: health,
        data_confidence: snapshot.map(|snapshot| snapshot.snapshot.data_confidence),
        orderbook_status: snapshot.map(|snapshot| snapshot.snapshot.orderbook_status),
        snapshot_execution_grade: snapshot.map(|snapshot| snapshot.snapshot.is_execution_grade),
        latency_execution_grade: latency.map(|latency| latency.is_execution_grade),
        missing_feeds: missing_liquidity_feeds(config, snapshot),
        max_total_latency_ms: latency.and_then(|latency| latency.max_total_latency_ms),
        max_orderbook_age_ms: latency.and_then(|latency| latency.max_orderbook_age_ms),
        max_signal_latency_ms: config.liquidity.max_signal_latency_ms,
        max_allowed_orderbook_age_ms: config.liquidity.max_orderbook_age_ms,
        depth_total_latency_ms: latency
            .and_then(|latency| latency.depth.as_ref())
            .and_then(|feed| feed.total_latency_ms),
        agg_trade_total_latency_ms: latency
            .and_then(|latency| latency.agg_trade.as_ref())
            .and_then(|feed| feed.total_latency_ms),
        book_ticker_total_latency_ms: latency
            .and_then(|latency| latency.book_ticker.as_ref())
            .and_then(|feed| feed.total_latency_ms),
        snapshot_generated_at: snapshot.map(|snapshot| snapshot.generated_at),
    }
}

fn liquidity_readiness_blockers(
    config: &Config,
    health: DataHealth,
    snapshot: Option<&crate::liquidity::service::contracts::LiquidityApiSnapshotV1>,
) -> Vec<String> {
    let Some(snapshot) = snapshot else {
        return vec!["snapshot_unavailable".to_string()];
    };
    let mut blockers = Vec::new();
    if health != DataHealth::Ready {
        blockers.push(format!("data_health_not_ready:{health:?}"));
    }
    if snapshot.snapshot.data_confidence != DataConfidence::High {
        blockers.push(format!(
            "data_confidence_not_high:{:?}",
            snapshot.snapshot.data_confidence
        ));
    }
    if snapshot.snapshot.orderbook_status != OrderBookStatus::Ready {
        blockers.push(format!(
            "orderbook_not_ready:{:?}",
            snapshot.snapshot.orderbook_status
        ));
    }
    if !snapshot.snapshot.is_execution_grade {
        blockers.push("snapshot_not_execution_grade".to_string());
    }
    let latency = &snapshot.snapshot.latency;
    if !latency.is_execution_grade {
        blockers.push("latency_not_execution_grade".to_string());
    }
    for feed in missing_liquidity_feeds(config, Some(snapshot)) {
        blockers.push(format!("missing_feed:{feed}"));
    }
    match latency.max_total_latency_ms {
        Some(value) if value > config.liquidity.max_signal_latency_ms => blockers.push(format!(
            "max_total_latency_exceeded:{value}>{}",
            config.liquidity.max_signal_latency_ms
        )),
        Some(_) => {}
        None => blockers.push("max_total_latency_missing".to_string()),
    }
    match latency.max_orderbook_age_ms {
        Some(value) if value > config.liquidity.max_orderbook_age_ms => blockers.push(format!(
            "max_orderbook_age_exceeded:{value}>{}",
            config.liquidity.max_orderbook_age_ms
        )),
        Some(_) => {}
        None => blockers.push("max_orderbook_age_missing".to_string()),
    }
    blockers
}

fn missing_liquidity_feeds(
    config: &Config,
    snapshot: Option<&crate::liquidity::service::contracts::LiquidityApiSnapshotV1>,
) -> Vec<String> {
    let Some(snapshot) = snapshot else {
        return vec![
            "depth".to_string(),
            "agg_trade".to_string(),
            "book_ticker".to_string(),
        ];
    };
    [
        (
            "depth",
            !feed_latency_is_fresh(config, snapshot.snapshot.latency.depth.as_ref()),
        ),
        (
            "agg_trade",
            !feed_latency_is_fresh(config, snapshot.snapshot.latency.agg_trade.as_ref()),
        ),
        (
            "book_ticker",
            !feed_latency_is_fresh(config, snapshot.snapshot.latency.book_ticker.as_ref()),
        ),
    ]
    .into_iter()
    .filter_map(|(feed, missing)| missing.then(|| feed.to_string()))
    .collect()
}

fn feed_latency_is_fresh(
    config: &Config,
    feed: Option<&crate::liquidity::service::contracts::FeedLatencySnapshot>,
) -> bool {
    feed.and_then(|feed| feed.total_latency_ms)
        .is_some_and(|value| value <= config.liquidity.max_signal_latency_ms)
}

#[cfg(test)]
#[allow(dead_code)]
fn high_confidence_snapshot_can_feed_strategy(
    config: &Config,
    liquidity_snapshot: &crate::liquidity::service::contracts::LiquidityApiSnapshotV1,
    health: DataHealth,
) -> bool {
    liquidity_snapshot_can_feed_strategy(
        liquidity_snapshot.snapshot.data_confidence,
        liquidity_snapshot.snapshot.orderbook_status,
        liquidity_snapshot.snapshot.is_execution_grade,
        health,
    ) && high_confidence_liquidity_ready(config, liquidity_snapshot)
}

fn high_confidence_liquidity_ready(
    config: &Config,
    liquidity_snapshot: &crate::liquidity::service::contracts::LiquidityApiSnapshotV1,
) -> bool {
    let latency = &liquidity_snapshot.snapshot.latency;
    liquidity_snapshot.snapshot.data_confidence == DataConfidence::High
        && liquidity_snapshot.snapshot.orderbook_status == OrderBookStatus::Ready
        && liquidity_snapshot.snapshot.is_execution_grade
        && feed_latency_is_fresh(config, latency.depth.as_ref())
        && feed_latency_is_fresh(config, latency.agg_trade.as_ref())
        && feed_latency_is_fresh(config, latency.book_ticker.as_ref())
        && latency.is_execution_grade
        && latency
            .max_total_latency_ms
            .is_some_and(|value| value <= config.liquidity.max_signal_latency_ms)
        && latency
            .max_orderbook_age_ms
            .is_some_and(|value| value <= config.liquidity.max_orderbook_age_ms)
}

fn mark_waiting_for_high_confidence(decision: &mut MarketDecision) {
    if !decision.grade.shows_key_levels() {
        decision.market_structure_context = None;
        decision
            .reasons
            .retain(|reason| !is_liquidity_execution_wait_reason(reason));
        return;
    }
    decision.advice = MarketAdvice::NoTrade;
    if matches!(decision.severity, AlertSeverity::Info) {
        decision.severity = AlertSeverity::Warning;
    }
    decision.market_structure_context = None;
    let reason = "高可信盘口未就绪，跳过执行级分析".to_string();
    if !decision.reasons.iter().any(|existing| existing == &reason) {
        decision.reasons.push(reason);
    }
}

fn is_liquidity_execution_wait_reason(reason: &str) -> bool {
    reason.contains("高可信盘口未就绪") || reason.contains("高可信执行确认未就绪")
}

#[cfg(test)]
#[allow(dead_code)]
fn mark_waiting_for_strategy_data(decision: &mut MarketDecision, health: DataHealth) {
    decision.advice = MarketAdvice::NoTrade;
    if matches!(decision.severity, AlertSeverity::Info) {
        decision.severity = AlertSeverity::Warning;
    }
    decision.market_structure_context = None;
    let stale_high_confidence_reason = "高可信盘口未就绪，跳过执行级分析";
    decision
        .reasons
        .retain(|reason| !reason.contains(stale_high_confidence_reason));
    let reason = match health {
        DataHealth::WarmingUp => "盘口已高可信，但策略仍在预热，跳过执行级分析",
        DataHealth::Stale => "盘口已高可信，但策略行情过期，跳过执行级分析",
        DataHealth::Degraded => "盘口已高可信，但策略行情连接降级/重连中，跳过执行级分析",
        DataHealth::Ready => "盘口已高可信，但策略数据未就绪，跳过执行级分析",
    }
    .to_string();
    if !decision.reasons.iter().any(|existing| existing == &reason) {
        decision.reasons.push(reason);
    }
}

fn market_stream_urls(
    env_base: Option<String>,
    default_bases: &[&str],
    streams: &[String],
) -> Vec<String> {
    let bases: Vec<String> = match env_base {
        Some(base) if !base.trim().is_empty() => vec![base],
        _ => default_bases
            .iter()
            .map(|base| (*base).to_string())
            .collect(),
    };
    bases
        .into_iter()
        .map(|base| combined_stream_url(&base, streams))
        .collect()
}

fn format_stream_urls_for_log(urls: &[String]) -> String {
    urls.join(" | ")
}

async fn run_market_stream_with_reconnect(
    urls: Vec<String>,
    sender: mpsc::Sender<MarketStreamMessage>,
    is_futures: bool,
    quiet_startup: bool,
) {
    if urls.is_empty() {
        warn!("market websocket has no endpoints configured");
        return;
    }
    let mut failures = 0_u32;
    let mut url_index = 0_usize;
    loop {
        let url = urls[url_index % urls.len()].clone();
        let connected_for = Instant::now();
        let idle_timeout = if is_futures {
            FUTURES_MARKET_STREAM_IDLE_TIMEOUT
        } else {
            SPOT_MARKET_STREAM_IDLE_TIMEOUT
        };
        let result =
            subscribe_market_stream(url.clone(), sender.clone(), is_futures, idle_timeout).await;
        if connected_for.elapsed() >= Duration::from_secs(30) {
            failures = 0;
            url_index = 0;
        } else {
            url_index = (url_index + 1) % urls.len();
        }
        failures = failures.saturating_add(1);
        let delay = market_stream_reconnect_delay_for_attempt(failures);
        let reason = match result {
            Ok(()) => format!("连接关闭；端点={url}"),
            Err(err) => format!("{}；端点={url}", concise_error(&err)),
        };
        let stream_label = if is_futures {
            "合约K线"
        } else {
            "现货K线"
        };
        let stale_note = if is_futures {
            "数据可能变旧"
        } else {
            "现货确认可能变旧"
        };
        if quiet_startup {
            debug!(
                "{} websocket disconnected: {}; {}; {}",
                stream_label,
                reason,
                cn_reconnect_delay(delay),
                stale_note
            );
        } else {
            warn!(
                "{} websocket disconnected: {}; {}",
                if is_futures { "futures" } else { "spot" },
                reason,
                en_reconnect_delay(delay)
            );
        }
        if !delay.is_zero() {
            tokio::time::sleep(delay).await;
        }
    }
}

fn market_stream_reconnect_delay_for_attempt(attempt: u32) -> Duration {
    match attempt {
        0 | 1 => Duration::ZERO,
        2 => Duration::from_secs(1),
        3 => Duration::from_secs(2),
        _ => Duration::from_secs(5),
    }
}

fn cn_reconnect_delay(delay: Duration) -> String {
    if delay.is_zero() {
        "立即重连".to_string()
    } else {
        format!("{}秒后重连", delay.as_secs())
    }
}

fn en_reconnect_delay(delay: Duration) -> String {
    if delay.is_zero() {
        "reconnecting immediately".to_string()
    } else {
        format!("reconnecting in {}s", delay.as_secs())
    }
}

#[cfg(test)]
#[allow(dead_code)]
fn liquidity_snapshot_can_feed_strategy(
    data_confidence: DataConfidence,
    orderbook_status: OrderBookStatus,
    is_execution_grade: bool,
    health: DataHealth,
) -> bool {
    data_confidence == DataConfidence::High
        && orderbook_status == OrderBookStatus::Ready
        && is_execution_grade
        && health == DataHealth::Ready
}

fn format_strategy_heartbeat_cn(
    config: &Config,
    live_window: &LiveWindowState,
    health: &HealthStatus,
    now: DateTime<Utc>,
    warmup: Option<&WarmupStatus>,
) -> String {
    let data_health = data_health(config, health, now);
    let kline_age_secs = (now - live_window.last_update).num_seconds().max(0);
    let price_age_ms = (now - live_window.price_last_update)
        .num_milliseconds()
        .max(0);
    let liquidity_age = live_window
        .liquidity_last_update
        .map(|updated_at| format_age_ms((now - updated_at).num_milliseconds().max(0)))
        .unwrap_or_else(|| "无".to_string());
    let warmup_detail = if warmup.is_some_and(|warmup| !warmup.is_complete()) {
        warmup
            .map(|warmup| format!(" | 样本={};不阻断", warmup.progress_label()))
            .unwrap_or_else(|| " | 样本=进度未知;不阻断".to_string())
    } else {
        String::new()
    };
    format!(
        "[保活] {} | 策略运行中 | 实时Alpha | 窗口第{}分钟 | 当前价={:.2} | 价格源={} | 数据={}{} | K线age={}s | 价格age={} | 盘口age={}",
        now.with_timezone(&chrono::Local).format("%H:%M:%S"),
        live_window.minute_in_window,
        live_window.current_price,
        format_price_source_compact(live_window.price_source),
        cn_data_health(data_health),
        warmup_detail,
        kline_age_secs,
        format_age_ms(price_age_ms),
        liquidity_age
    )
}

fn format_scan_decision_cn(decision: &MarketDecision) -> String {
    let show_key_levels = decision.grade.shows_key_levels();
    let reasons = format_scan_reasons(decision, show_key_levels);
    if let Some(alpha) = decision.alpha_decision.as_ref() {
        return format_alpha_scan_decision_cn(decision, alpha, &reasons);
    }
    format_alpha_idle_decision_cn(decision)
}

fn format_alpha_idle_decision_cn(decision: &MarketDecision) -> String {
    format!(
        "[实时观察] 第{}分钟 | Alpha未命中 | 行情噪音存在，持续过滤中 | 数据={} | 执行=false",
        decision.scan_minute,
        cn_data_health(decision.data_health)
    )
}

fn should_emit_realtime_display(
    decision: &MarketDecision,
    last_idle_display_minute: &mut Option<i64>,
) -> bool {
    let Some(alpha) = decision.alpha_decision.as_ref() else {
        return false;
    };
    if !matches!(
        alpha.signal.expectancy_grade,
        AlphaExpectancyGrade::S | AlphaExpectancyGrade::A
    ) {
        return false;
    }
    let minute_key = decision.ts.div_euclid(60_000);
    if *last_idle_display_minute == Some(minute_key) {
        return false;
    }
    *last_idle_display_minute = Some(minute_key);
    true
}

#[allow(dead_code)]
#[cfg(test)]
fn format_legacy_scan_decision_cn(decision: &MarketDecision, reasons: &str) -> String {
    let show_key_levels = decision.grade.shows_key_levels();
    let liquidity_diagnostics = format_liquidity_diagnostics_cn(decision);
    let waiting_for_high_confidence = decision_waiting_for_high_confidence(decision);
    let waiting_for_strategy_data = decision_waiting_for_strategy_data(decision);
    let has_structure_context = decision.market_structure_context.is_some();
    let (structure_phase, trade_location) = if waiting_for_strategy_data && !has_structure_context {
        (
            "等待策略数据就绪",
            "执行=false\n卡点=策略数据未就绪\n关键位点=盘口已高可信；策略基础数据仍在预热/过期，本轮不输出触发位/开仓区/失效位".to_string(),
        )
    } else if !show_key_levels {
        (
            "等级不足，未进入结构判断",
            "执行=false\n卡点=等级不足\n关键位点=仅A/B展示；当前质量不足，不输出触发位/开仓区/失效位".to_string(),
        )
    } else if waiting_for_high_confidence && !has_structure_context {
        (
            "等待高可信盘口",
            "执行=false\n卡点=盘口未执行级\n关键位点=等待高可信盘口；未拿到 HIGH + execution-grade + depth/aggTrade/bookTicker，本轮不输出触发位/开仓区/失效位".to_string(),
        )
    } else if let Some(context) = decision.market_structure_context.as_ref() {
        let execution_conclusion = if context.execution_allowed {
            "执行结论=可执行；只在开仓区内执行，跌破/突破失效位立刻失效"
        } else {
            "执行结论=不开单；只观察触发位，等待确认位、盘口可信度和安全垫同时通过"
        };
        let blocker = cn_execution_blocker(context);
        let candidate_plan_formed = context.confirmation_level.is_some()
            && context.entry_zone.is_some()
            && context.invalidation_level.is_some()
            && context.first_target.is_some();
        let location_line = if context.execution_allowed {
            format!(
                "交易位置：触发位={} | 确认位={} | 开仓区={} | 失效位={} | 第一目标={}",
                optional_price_label(context.trigger_level, "未形成"),
                optional_price_label(context.confirmation_level, "等待确认"),
                optional_zone_label(context.entry_zone, "未开放"),
                optional_price_label(context.invalidation_level, "未形成"),
                optional_price_label(context.first_target, "未形成"),
            )
        } else if candidate_plan_formed {
            format!(
                "候选位置：触发位={} | 确认位={} | 开仓区={} | 失效位={} | 第一目标={}",
                optional_price_label(context.trigger_level, "未形成"),
                optional_price_label(context.confirmation_level, "等待确认"),
                optional_zone_label(context.entry_zone, "未开放"),
                optional_price_label(context.invalidation_level, "未形成"),
                optional_price_label(context.first_target, "未形成"),
            )
        } else {
            format!(
                "观察位置：触发位={} | 执行位置=未生成 | 确认位={} | 开仓区={} | 失效位={} | 第一目标={}",
                optional_price_label(context.trigger_level, "未形成"),
                optional_price_label(context.confirmation_level, "等待确认"),
                optional_zone_label(context.entry_zone, "未开放"),
                optional_price_label(context.invalidation_level, "未形成"),
                optional_price_label(context.first_target, "未形成"),
            )
        };
        (
            cn_market_structure_phase(context.phase),
            format!(
                "{}\n卡点={}\n交易模板={} | 安全垫={:?} | 执行={}\n{}\n流动性={}",
                execution_conclusion,
                blocker,
                cn_setup_type(context.setup_type),
                context.safety_buffer_grade,
                context.execution_allowed,
                location_line,
                context.liquidity_reason,
            ),
        )
    } else {
        (
            "未接入",
            "执行=false\n卡点=结构模块未接入\n关键位点=仅A/B展示；盘口未达到策略可用门槛或结构模块未接入".to_string(),
        )
    };
    format!(
        "[扫描结果] 第{}分钟 | 等级={} | 状态={} | 方向={} | 建议={} | 数据={} | 分数={}/100\n结构阶段={}\n{}\n{}\n原因：{}",
        decision.scan_minute,
        decision.grade.label(),
        cn_market_state(decision.state),
        cn_direction(decision.direction),
        cn_advice(decision.advice),
        cn_data_health(decision.data_health),
        decision.score,
        structure_phase,
        trade_location,
        liquidity_diagnostics,
        reasons
    )
}

fn format_alpha_scan_decision_cn(
    decision: &MarketDecision,
    alpha: &AlphaDecision,
    _reasons: &str,
) -> String {
    let confirmation = alpha
        .liquidity
        .as_ref()
        .map(|liquidity| {
            let notes = if liquidity.notes.is_empty() {
                String::new()
            } else {
                format!("；备注={}", liquidity.notes.join("；"))
            };
            if liquidity.confirmed {
                format!("通过(score={}){}", liquidity.score, notes)
            } else if liquidity.blockers.is_empty() {
                format!("未通过(score={})：流动性评分不足{}", liquidity.score, notes)
            } else {
                format!(
                    "未通过(score={})：{}{}",
                    liquidity.score,
                    liquidity.blockers.join("；"),
                    notes
                )
            }
        })
        .unwrap_or_else(|| "等待盘口确认".to_string());
    let plan = alpha
        .plan
        .as_ref()
        .map(|plan| {
            format!(
                "位置\n  入场={:.2}\n  开仓区={:.2}-{:.2}\n  止损={:.2} | 目标={:.2} | 持有={}m",
                plan.entry_price,
                plan.entry_zone_low,
                plan.entry_zone_high,
                plan.stop_loss,
                plan.take_profit,
                plan.max_hold_minutes
            )
        })
        .unwrap_or_else(|| "位置\n  等待盘口价格生成".to_string());
    let blocker = if alpha.blockers.is_empty() {
        "观察模式".to_string()
    } else {
        alpha.blockers.join("；")
    };
    let time_sync = format_alpha_time_sync_cn(decision);
    let liquidity_diagnostics = format_liquidity_diagnostics_cn(decision);
    format!(
        "[Alpha结果] 第{}分钟\n机会\n  周期=10m | 方向={} | Alpha={} | 质量={}({}/100) | 期望={:+.3}R\n{}\n执行\n  false | 盘口确认={} | 卡点={}\n{}\n{}",
        decision.scan_minute,
        cn_direction(alpha.signal.direction),
        alpha.signal.rule_label,
        alpha.signal.expectancy_grade.label(),
        alpha.signal.score,
        alpha.signal.expectancy_r,
        time_sync,
        confirmation,
        blocker,
        plan,
        liquidity_diagnostics
    )
}

fn format_alpha_time_sync_cn(decision: &MarketDecision) -> String {
    let conclusion_time = Utc::now();
    let kline_time = format_local_time_ms(decision.features.ts);
    let Some(snapshot) = decision.liquidity_context.as_ref() else {
        return format!(
            "时间\n  结论={} | K线={} | 盘口=无快照",
            format_local_time(conclusion_time),
            kline_time
        );
    };
    let snapshot_time = snapshot.generated_at;
    let age_ms = (conclusion_time - snapshot_time).num_milliseconds().max(0);
    format!(
        "时间\n  结论={} | K线={} | 盘口={}前({}) | 价格源={}",
        format_local_time(conclusion_time),
        kline_time,
        format_age_ms(age_ms),
        format_local_time(snapshot_time),
        format_price_source_compact(snapshot.snapshot.liquidity_map.current_price_source)
    )
}

fn format_local_time_ms(ts_ms: i64) -> String {
    Utc.timestamp_millis_opt(ts_ms)
        .single()
        .map(format_local_time)
        .unwrap_or_else(|| "未知".to_string())
}

fn format_local_time(time: DateTime<Utc>) -> String {
    time.with_timezone(&Local).format("%H:%M:%S").to_string()
}

fn format_age_ms(age_ms: i64) -> String {
    if age_ms < 1_000 {
        format!("{age_ms}ms")
    } else {
        format!("{:.1}s", age_ms as f64 / 1_000.0)
    }
}

fn format_price_source_compact(source: CurrentPriceSource) -> &'static str {
    match source {
        CurrentPriceSource::AggTradeLast => "aggTrade",
        CurrentPriceSource::ContinuousKlineLiveClose => "K线实时close",
        CurrentPriceSource::ContinuousKlineClosedClose => "K线已收close",
        CurrentPriceSource::Unavailable => "不可用",
    }
}

fn format_liquidity_diagnostics_cn(decision: &MarketDecision) -> String {
    let Some(snapshot) = decision.liquidity_context.as_ref() else {
        return "盘口诊断=无快照".to_string();
    };
    let payload = &snapshot.snapshot;
    let latency = &payload.latency;
    let monitor = payload
        .liquidity_map
        .monitor
        .as_ref()
        .or(payload.monitor.as_ref());
    let confidence = match payload.data_confidence {
        DataConfidence::High => "HIGH",
        DataConfidence::Medium => "MEDIUM",
        DataConfidence::Low => "LOW",
    };
    let execution = if payload.is_execution_grade && latency.is_execution_grade {
        "执行级"
    } else {
        "非执行级"
    };
    let cvd = monitor
        .and_then(|monitor| monitor.trade_flow.as_ref())
        .map(|flow| format!("{:?}", flow.cvd_trend))
        .unwrap_or_else(|| "缺失".to_string());
    let depth_pressure = monitor
        .map(|monitor| format!("{:?}", monitor.depth_pressure))
        .unwrap_or_else(|| "缺失".to_string());
    format!(
        "盘口\n  状态={}/{} | CVD={} | 深度压力={}\n  延迟 depth={} | orderbook={} | aggTrade={} | bookTicker={}",
        confidence,
        execution,
        cvd,
        depth_pressure,
        feed_latency_label(latency.depth.as_ref()),
        optional_ms_label(latency.max_orderbook_age_ms),
        feed_latency_label(latency.agg_trade.as_ref()),
        feed_latency_label(latency.book_ticker.as_ref()),
    )
}

fn feed_latency_label(
    feed: Option<&crate::liquidity::service::contracts::FeedLatencySnapshot>,
) -> String {
    optional_ms_label(feed.and_then(|feed| feed.total_latency_ms))
}

fn optional_ms_label(value: Option<i64>) -> String {
    value
        .map(|value| format!("{value}ms"))
        .unwrap_or_else(|| "缺失".to_string())
}

fn format_scan_reasons(decision: &MarketDecision, show_key_levels: bool) -> String {
    let reasons: Vec<&str> = decision
        .reasons
        .iter()
        .map(String::as_str)
        .filter(|reason| show_key_levels || !is_liquidity_execution_wait_reason(reason))
        .collect();
    if reasons.is_empty() {
        "无".to_string()
    } else {
        reasons.join(" / ")
    }
}

#[cfg(test)]
fn cn_execution_blocker(context: &crate::market_structure::MarketStructureContext) -> &'static str {
    if context.execution_allowed {
        return "无";
    }
    if context.liquidity_reason.contains("策略数据未就绪") {
        return "策略数据未就绪；候选位置已生成";
    }
    if context.liquidity_reason.contains("35K结构冲突") {
        return "35K结构冲突";
    }
    if context.liquidity_reason.contains("B级仅候选") {
        return "B级仅候选，A-以上才允许执行";
    }
    if context.liquidity_reason.contains("盘口未达执行级") {
        return "盘口未执行级；候选位置已生成";
    }
    if context.liquidity_reason.contains("盘口低可信或延迟超标") {
        return "盘口未执行级";
    }
    if context.entry_zone.is_some()
        && matches!(
            context.safety_buffer_grade,
            crate::market_structure::SafetyBufferGrade::C
        )
    {
        return "安全垫不足";
    }
    if context.liquidity_reason.contains("候选位置") {
        return "候选计划，等待成交/盘口确认";
    }
    match context.phase {
        crate::market_structure::MarketStructurePhase::NoTradeMiddle => "区间中部无交易结构",
        crate::market_structure::MarketStructurePhase::ObserveTrigger => {
            "只到触发位，确认位/开仓区未形成"
        }
        crate::market_structure::MarketStructurePhase::SweepInProgress => {
            "扫流动性进行中，等待回到确认位"
        }
        crate::market_structure::MarketStructurePhase::ConfirmationPending => "等待确认位",
        crate::market_structure::MarketStructurePhase::EntryWindowOpen => "执行条件未完全通过",
        crate::market_structure::MarketStructurePhase::EntryExpired => "入场已过期",
    }
}

#[cfg(test)]
fn decision_waiting_for_high_confidence(decision: &MarketDecision) -> bool {
    decision
        .reasons
        .iter()
        .any(|reason| reason.contains("高可信盘口未就绪"))
}

#[cfg(test)]
fn decision_waiting_for_strategy_data(decision: &MarketDecision) -> bool {
    decision
        .reasons
        .iter()
        .any(|reason| is_strategy_data_wait_reason(reason))
}

#[cfg(test)]
fn is_strategy_data_wait_reason(reason: &str) -> bool {
    reason.contains("策略数据未就绪")
        || reason.contains("策略仍在预热")
        || reason.contains("策略行情过期")
        || reason.contains("策略行情连接降级/重连中")
}

fn cn_data_health(health: DataHealth) -> &'static str {
    match health {
        DataHealth::Ready => "就绪",
        DataHealth::WarmingUp => "预热中",
        DataHealth::Degraded => "降级",
        DataHealth::Stale => "过期",
    }
}

#[cfg(test)]
fn cn_market_structure_phase(phase: crate::market_structure::MarketStructurePhase) -> &'static str {
    match phase {
        crate::market_structure::MarketStructurePhase::NoTradeMiddle => "区间中部不交易",
        crate::market_structure::MarketStructurePhase::ObserveTrigger => "观察触发位",
        crate::market_structure::MarketStructurePhase::SweepInProgress => "扫流动性进行中",
        crate::market_structure::MarketStructurePhase::ConfirmationPending => "等待确认",
        crate::market_structure::MarketStructurePhase::EntryWindowOpen => "可执行窗口",
        crate::market_structure::MarketStructurePhase::EntryExpired => "入场已过期",
    }
}

#[cfg(test)]
fn cn_setup_type(setup_type: crate::market_structure::SetupType) -> &'static str {
    match setup_type {
        crate::market_structure::SetupType::None => "无",
        crate::market_structure::SetupType::BreakdownRetestShort => "跌破反抽做空",
        crate::market_structure::SetupType::BreakoutRetestLong => "突破回踩做多",
        crate::market_structure::SetupType::UpperSweepFailureShort => "上扫失败做空",
        crate::market_structure::SetupType::LowerSweepFailureLong => "下扫失败做多",
    }
}

#[cfg(test)]
fn optional_price_label(value: Option<f64>, missing_label: &str) -> String {
    value
        .map(|price| format!("{price:.2}"))
        .unwrap_or_else(|| missing_label.to_string())
}

#[cfg(test)]
fn optional_zone_label(
    value: Option<crate::market_structure::PriceZone>,
    missing_label: &str,
) -> String {
    value
        .map(|zone| format!("{:.2}-{:.2}", zone.low, zone.high))
        .unwrap_or_else(|| missing_label.to_string())
}

fn concise_error(err: &anyhow::Error) -> String {
    let mut messages = err
        .chain()
        .map(|cause| sanitize_error_message(&cause.to_string()))
        .filter(|message| !message.is_empty())
        .collect::<Vec<_>>();
    messages.dedup();
    messages.join(": ")
}

fn sanitize_error_message(message: &str) -> String {
    message
        .split("https://")
        .next()
        .unwrap_or(message)
        .trim()
        .trim_end_matches(':')
        .trim()
        .to_string()
}

#[cfg(test)]
fn cn_market_state(state: crate::types::MarketState) -> &'static str {
    match state {
        crate::types::MarketState::TrendUp => "上行趋势",
        crate::types::MarketState::TrendDown => "下行趋势",
        crate::types::MarketState::Chop => "震荡",
        crate::types::MarketState::LiquiditySweep => "扫流动性",
        crate::types::MarketState::ExtremeVol => "极端波动",
        crate::types::MarketState::NoTrade => "不交易",
    }
}

fn cn_direction(direction: MarketDirection) -> &'static str {
    match direction {
        MarketDirection::Long => "偏多",
        MarketDirection::Short => "偏空",
        MarketDirection::Range => "区间",
    }
}

#[cfg(test)]
fn cn_advice(advice: MarketAdvice) -> &'static str {
    match advice {
        MarketAdvice::AllowTrade => "允许观察执行",
        MarketAdvice::SmallSize => "小仓观察",
        MarketAdvice::NoTrade => "不交易",
    }
}

fn quiet_ticks_enabled() -> bool {
    std::env::var("QUIET_TICKS")
        .map(|value| matches!(value.as_str(), "1" | "true" | "TRUE" | "yes" | "YES"))
        .unwrap_or(false)
}

fn due_scan_key(
    config: &Config,
    last_scan_key: Option<(i64, u32)>,
    now: DateTime<Utc>,
    scan_minute: u32,
) -> Option<(i64, u32)> {
    let realtime_bucket = now
        .timestamp_millis()
        .div_euclid(realtime_alpha_bucket_ms(config));
    let key = (realtime_bucket, scan_minute);
    (last_scan_key != Some(key)).then_some(key)
}

fn realtime_alpha_bucket_ms(_config: &Config) -> i64 {
    5_000
}

fn initialize_live_window(
    config: &Config,
    futures_1m: &RollingBuffer<Candle>,
    now: DateTime<Utc>,
) -> (LiveWindowState, bool) {
    if let Some(last_candle) = futures_1m.last().cloned() {
        let window_open = futures_1m
            .iter()
            .rev()
            .find(|c| ((c.open_time / 60_000) % config.event_window.length as i64) == 0)
            .map(|c| c.open)
            .unwrap_or(last_candle.open);
        (
            LiveWindowState {
                window_open,
                current_price: last_candle.close,
                window_ret: if window_open.abs() <= f64::EPSILON {
                    0.0
                } else {
                    last_candle.close / window_open - 1.0
                },
                window_cross_count: 0,
                minute_in_window: now.minute() % config.event_window.length,
                last_update: now,
                price_last_update: now,
                price_source: Default::default(),
                liquidity_last_update: None,
            },
            false,
        )
    } else {
        (
            LiveWindowState {
                window_open: 0.0,
                current_price: 0.0,
                window_ret: 0.0,
                window_cross_count: 0,
                minute_in_window: now.minute() % config.event_window.length,
                last_update: now,
                price_last_update: now,
                price_source: Default::default(),
                liquidity_last_update: None,
            },
            true,
        )
    }
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;
    use std::fs;
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    use std::time::Duration;

    use chrono::{TimeZone, Utc};

    use super::{
        AlphaPaperSettlementCsvRow, WarmupStatus, alpha_paper_outcome,
        append_alpha_paper_settlement_csv, append_warmup_progress_reason,
        apply_liquidity_snapshot_to_decision, apply_realtime_fallback_snapshot_to_decision,
        closed_recent_seed, concise_error, due_scan_key, fetch_open_interest_with_retries,
        format_legacy_scan_decision_cn, format_scan_decision_cn, format_scan_reasons,
        format_strategy_heartbeat_cn, futures_1m_warmup_required,
        high_confidence_snapshot_can_feed_strategy, initialize_live_window,
        liquidity_readiness_diagnostics, liquidity_readiness_diagnostics_with_decision,
        liquidity_snapshot_can_feed_strategy, mark_waiting_for_high_confidence,
        market_stream_reconnect_delay_for_attempt, market_stream_urls, push_closed_candle,
        quiet_ticks_enabled, should_emit_realtime_display, spot_1m_warmup_required,
        update_live_window_realtime_price, wait_for_high_confidence_snapshot,
    };
    use crate::{
        buffer::rolling::RollingBuffer,
        config::Config,
        liquidity::{
            domain::types::{
                AbsorptionSignal, CurrentPriceSource, DataConfidence, DepthPressure, LiquidityMap,
                LiquiditySide, LiquidityStatus, MonitorSnapshot, OrderBookStatus, SpoofRisk,
                WallEventSummary, WallQuality,
            },
            service::contracts::{
                FeedLatencySnapshot, HighSignalDisplayMode, LiquidityApiSnapshotV1,
                LiquidityFeedKind, LiquidityLatencySnapshot, LiquiditySnapshotPayloadV1,
                MarketClockSnapshot,
            },
        },
        state::classifier::HealthStatus,
        types::{
            AlertSeverity, Candle, DataHealth, FeatureSnapshot, KlineStructureBias,
            KlineStructureSetup, KlineStructureSnapshot, LiveWindowState, MarketAdvice,
            MarketDecision, MarketDirection, MarketGrade, MarketState, OiPoint, OiState,
        },
    };

    fn candle(open_time: i64, open: f64, close: f64) -> Candle {
        Candle {
            open_time,
            close_time: open_time + 60_000,
            open,
            high: open.max(close),
            low: open.min(close),
            close,
            volume: 1.0,
            is_closed: true,
        }
    }

    fn candle_with_close_time(open_time: i64, close_time: i64) -> Candle {
        Candle {
            open_time,
            close_time,
            open: 100.0,
            high: 101.0,
            low: 99.0,
            close: 100.5,
            volume: 1.0,
            is_closed: true,
        }
    }

    fn feed_latency(feed: LiquidityFeedKind) -> FeedLatencySnapshot {
        let now = Utc::now();
        FeedLatencySnapshot {
            feed,
            exchange_event_time: Some(now),
            transaction_time: Some(now),
            local_received_at: Some(now),
            engine_processed_at: now,
            emitted_at: now,
            feed_latency_ms: Some(0),
            engine_latency_ms: Some(0),
            total_latency_ms: Some(50),
        }
    }

    fn format_legacy_decision_cn_for_test(decision: &MarketDecision) -> String {
        let reasons = format_scan_reasons(decision, decision.grade.shows_key_levels());
        format_legacy_scan_decision_cn(decision, &reasons)
    }

    #[tokio::test]
    async fn open_interest_refresh_retries_transient_failures() {
        let attempts = Arc::new(AtomicUsize::new(0));
        let outcome = fetch_open_interest_with_retries(
            Duration::from_secs(1),
            &[Duration::ZERO, Duration::ZERO],
            || {
                let attempts = attempts.clone();
                async move {
                    let attempt = attempts.fetch_add(1, Ordering::SeqCst) + 1;
                    if attempt < 3 {
                        anyhow::bail!("temporary oi failure");
                    }
                    Ok(OiPoint {
                        ts: 1_000,
                        open_interest: 42.0,
                    })
                }
            },
        )
        .await;

        assert_eq!(attempts.load(Ordering::SeqCst), 3);
        assert_eq!(outcome.attempts, 3);
        assert!(outcome.error.is_none());
        assert_eq!(outcome.point.expect("OI point").open_interest, 42.0);
    }

    fn confirmed_wall(price: f64, side: LiquiditySide) -> WallEventSummary {
        WallEventSummary {
            price,
            side,
            notional_usdt: 12_000_000.0,
            persistence_secs: 35,
            reliable: true,
            quality: WallQuality::Absorbing,
            spoof_risk: SpoofRisk::Low,
            absorption_signal: AbsorptionSignal::Strong,
            spoof_score: 0,
            absorption_score: 80,
            trade_confirmation_qty: 20.0,
            refill_ratio: 0.8,
            reasons: vec!["confirmed wall".to_string()],
        }
    }

    fn high_confidence_liquidity_snapshot_with_entry() -> LiquidityApiSnapshotV1 {
        high_confidence_liquidity_snapshot_with_entry_at(99_120.0)
    }

    fn high_confidence_liquidity_snapshot_with_entry_at(
        current_price: f64,
    ) -> LiquidityApiSnapshotV1 {
        let now = Utc::now();
        let map = LiquidityMap {
            status: LiquidityStatus::Ready,
            orderbook_status: OrderBookStatus::Ready,
            current_price,
            current_price_source: CurrentPriceSource::AggTradeLast,
            range_high: Some(99_700.0),
            range_low: Some(99_000.0),
            window_open: 99_500.0,
            window_high: Some(99_700.0),
            window_low: Some(99_000.0),
            orderbook_summary: None,
            above: Vec::new(),
            below: Vec::new(),
            structure_profiles: Vec::new(),
            monitor: Some(MonitorSnapshot {
                data_confidence: DataConfidence::High,
                orderbook_age_ms: Some(50),
                trade_flow: None,
                depth_bands: Vec::new(),
                depth_pressure: DepthPressure::Mixed,
                wall_events: vec![
                    confirmed_wall(99_000.0, LiquiditySide::Below),
                    confirmed_wall(99_700.0, LiquiditySide::Above),
                ],
            }),
        };
        LiquidityApiSnapshotV1 {
            schema_version: "v1".to_string(),
            generated_at: now,
            symbol: "BTCUSDT".to_string(),
            refresh_ms: 500,
            snapshot: LiquiditySnapshotPayloadV1 {
                monitor: map.monitor.clone(),
                high_signal: None,
                pinned_high_signal: None,
                high_signal_display_mode: HighSignalDisplayMode::None,
                orderbook_status: map.orderbook_status,
                data_confidence: DataConfidence::High,
                liquidity_map: map,
                latency: LiquidityLatencySnapshot {
                    depth: Some(feed_latency(LiquidityFeedKind::Depth)),
                    agg_trade: Some(feed_latency(LiquidityFeedKind::AggTrade)),
                    book_ticker: Some(feed_latency(LiquidityFeedKind::BookTicker)),
                    freshest: Some(feed_latency(LiquidityFeedKind::AggTrade)),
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
                signal_age_ms: Some(0),
                is_execution_grade: true,
            },
        }
    }

    fn b_grade_decision() -> MarketDecision {
        MarketDecision {
            ts: 1,
            window_start: 0,
            scan_minute: 3,
            data_health: DataHealth::Ready,
            grade: MarketGrade::B,
            state: MarketState::TrendDown,
            direction: MarketDirection::Short,
            advice: MarketAdvice::SmallSize,
            severity: AlertSeverity::Info,
            score: 60,
            oi_state: OiState::Healthy,
            reasons: vec!["fakeout rate is high".into()],
            alpha_decision: None,
            alpha_candidates: Vec::new(),
            market_structure_context: None,
            liquidity_context: None,
            features: FeatureSnapshot::default(),
        }
    }

    fn a_minus_decision_with_35k_bias(bias: KlineStructureBias) -> MarketDecision {
        MarketDecision {
            ts: 1,
            window_start: 0,
            scan_minute: 3,
            data_health: DataHealth::Ready,
            grade: MarketGrade::AMinus,
            state: match bias {
                KlineStructureBias::Long => MarketState::TrendUp,
                KlineStructureBias::Short => MarketState::TrendDown,
                KlineStructureBias::Range => MarketState::Chop,
            },
            direction: match bias {
                KlineStructureBias::Long => MarketDirection::Long,
                KlineStructureBias::Short => MarketDirection::Short,
                KlineStructureBias::Range => MarketDirection::Range,
            },
            advice: MarketAdvice::SmallSize,
            severity: AlertSeverity::Info,
            score: 75,
            oi_state: OiState::Healthy,
            reasons: vec!["35K structure bias long".into()],
            alpha_decision: None,
            alpha_candidates: Vec::new(),
            market_structure_context: None,
            liquidity_context: None,
            features: FeatureSnapshot {
                kline_structure: KlineStructureSnapshot {
                    ready: true,
                    bias,
                    setup: match bias {
                        KlineStructureBias::Long => KlineStructureSetup::LongSweepReclaim,
                        KlineStructureBias::Short => KlineStructureSetup::ShortSweepRejection,
                        KlineStructureBias::Range => KlineStructureSetup::None,
                    },
                    range_high_35: Some(99_700.0),
                    range_low_35: Some(99_000.0),
                    mid_35: Some(99_350.0),
                    position_in_range: Some(0.65),
                    quality_score: 75,
                    sweep_reclaim: bias != KlineStructureBias::Range,
                },
                ..FeatureSnapshot::default()
            },
        }
    }

    fn d_grade_decision() -> MarketDecision {
        MarketDecision {
            ts: 1,
            window_start: 0,
            scan_minute: 8,
            data_health: DataHealth::Ready,
            grade: MarketGrade::D,
            state: MarketState::LiquiditySweep,
            direction: MarketDirection::Range,
            advice: MarketAdvice::NoTrade,
            severity: AlertSeverity::Danger,
            score: 35,
            oi_state: OiState::Healthy,
            reasons: vec![
                "10m/5m trend alignment is weak".into(),
                "fakeout rate is high".into(),
            ],
            alpha_decision: None,
            alpha_candidates: Vec::new(),
            market_structure_context: None,
            liquidity_context: None,
            features: FeatureSnapshot::default(),
        }
    }

    fn live_window_at(price: f64) -> LiveWindowState {
        let now = Utc::now();
        LiveWindowState {
            window_open: price,
            current_price: price,
            window_ret: 0.0,
            window_cross_count: 0,
            minute_in_window: 3,
            last_update: now,
            price_last_update: now,
            price_source: Default::default(),
            liquidity_last_update: None,
        }
    }

    fn test_alpha_decision(
        direction: MarketDirection,
        liquidity_confirmed: bool,
        liquidity_blockers: Vec<String>,
    ) -> crate::alpha::AlphaDecision {
        crate::alpha::AlphaDecision {
            signal: crate::alpha::AlphaSignal {
                rule_id: if direction == MarketDirection::Short {
                    crate::alpha::AlphaRuleId::R2sHq
                } else {
                    crate::alpha::AlphaRuleId::R2lHqPbDeep
                },
                rule_label: if direction == MarketDirection::Short {
                    crate::alpha::AlphaRuleId::R2sHq.label().to_string()
                } else {
                    crate::alpha::AlphaRuleId::R2lHqPbDeep.label().to_string()
                },
                direction,
                score: 92,
                expectancy_grade: crate::alpha::AlphaExpectancyGrade::S,
                win_rate: 0.71,
                expectancy_r: 0.30,
                risk_bps: 13.0,
                payout_r: 0.8,
                max_hold_minutes: 10,
                min_liquidity_score: 60,
                matched: true,
                reasons: vec!["test alpha".to_string()],
            },
            liquidity: Some(crate::alpha::AlphaLiquidityConfirmation {
                confirmed: liquidity_confirmed,
                score: if liquidity_confirmed { 90 } else { 55 },
                data_confidence: DataConfidence::High,
                execution_grade: true,
                cvd_trend: None,
                depth_pressure: None,
                supportive_wall_quality: None,
                blockers: liquidity_blockers.clone(),
                notes: Vec::new(),
            }),
            plan: None,
            shadow_only: true,
            execution_allowed: false,
            blockers: liquidity_blockers,
        }
    }

    #[test]
    fn alpha_paper_outcome_uses_ten_minute_event_direction() {
        let long_win = alpha_paper_outcome(MarketDirection::Long, 100.0, 101.0);
        assert_eq!(long_win.label, "WIN");
        assert!(long_win.win);
        assert!((long_win.return_bps - 100.0).abs() < 1e-9);

        let short_win = alpha_paper_outcome(MarketDirection::Short, 100.0, 99.0);
        assert_eq!(short_win.label, "WIN");
        assert!(short_win.win);
        assert!((short_win.return_bps - 100.0).abs() < 1e-9);

        let long_loss = alpha_paper_outcome(MarketDirection::Long, 100.0, 99.0);
        assert_eq!(long_loss.label, "LOSS");
        assert!(!long_loss.win);
        assert!((long_loss.return_bps + 100.0).abs() < 1e-9);
    }

    #[test]
    fn append_alpha_paper_settlement_csv_writes_header_and_cumulative_stats() {
        let path = std::env::temp_dir().join(format!(
            "alpha_paper_settlements_{}_{}.csv",
            std::process::id(),
            Utc::now().timestamp_nanos_opt().unwrap_or_default()
        ));
        let row = AlphaPaperSettlementCsvRow {
            signal_time: "10:00:00".to_string(),
            settle_time: "10:10:00".to_string(),
            alpha: "R2S-HQ".to_string(),
            direction: "偏空".to_string(),
            grade: "A".to_string(),
            score: 88,
            entry_price: 100.0,
            settle_price: 99.0,
            return_bps: 100.0,
            outcome: "WIN".to_string(),
            win: true,
            scan_minute: 3,
            expectancy_r: 0.24,
            win_rate_at_signal: 0.69,
            risk_bps: 12.0,
            payout_r: 0.8,
            max_hold_minutes: 10,
            kline_time: "10:00:00".to_string(),
            liquidity_time: "10:00:00".to_string(),
            liquidity_age_ms_at_signal: Some(120),
            period: "10m".to_string(),
            period_start_time: "10:00:00".to_string(),
            period_end_time: "10:10:00".to_string(),
            entry_reason: "R2S-HQ;35K structure bias short;CVD down".to_string(),
            decision_reasons: "35K structure bias short | fakeout rate is high".to_string(),
            signal_reasons: "short pullback confirmed".to_string(),
            alpha_blockers: "supportive wall confirmation missing".to_string(),
            liquidity_confirmed: false,
            liquidity_blockers: "supportive wall confirmation missing".to_string(),
            data_health: "Ready".to_string(),
            kline_structure: "Short:ShortContinuation".to_string(),
            kline_quality_score: 60,
            kline_position_in_range: Some(-0.24),
            supertrend_1m: "Short".to_string(),
            supertrend_5m: "Short".to_string(),
            pullback_summary: "ema_stack=Short depth=35.50 touchEMA25=true touchST=true reclaimEMA7=false confirmBars=1".to_string(),
            liquidity_summary: "conf=High exec=true cvd=Down depth=SellStrengthening".to_string(),
            feature_snapshot_json: "{\"fakeout_rate\":0.5}".to_string(),
            alpha_candidates_json: "[{\"rule_label\":\"R2S-HQ\"}]".to_string(),
            liquidity_snapshot_json: "{\"generated_at\":\"2026-06-18T10:00:00Z\"}".to_string(),
            cumulative_samples: 1,
            cumulative_wins: 1,
            cumulative_win_rate: 1.0,
        };

        append_alpha_paper_settlement_csv(path.clone(), &row).expect("append csv");
        let contents = fs::read_to_string(&path).expect("read csv");
        let _ = fs::remove_file(&path);

        assert!(contents.contains("signal_time,settle_time,alpha"));
        assert!(contents.contains("period,period_start_time,period_end_time"));
        assert!(contents.contains("entry_reason,decision_reasons,signal_reasons"));
        assert!(
            contents
                .contains("feature_snapshot_json,alpha_candidates_json,liquidity_snapshot_json")
        );
        assert!(contents.contains("R2S-HQ,偏空,A,88"));
        assert!(contents.contains("R2S-HQ;35K structure bias short;CVD down"));
        assert!(contents.contains("10m,10:00:00,10:10:00"));
        assert!(contents.contains(",1,1,1.000000"));
    }

    #[test]
    fn append_alpha_paper_settlement_csv_rotates_incompatible_legacy_header() {
        let path = std::env::temp_dir().join(format!(
            "alpha_paper_legacy_{}_{}.csv",
            std::process::id(),
            Utc::now().timestamp_nanos_opt().unwrap_or_default()
        ));
        fs::write(&path, "old_header\nold_value\n").expect("write legacy csv");
        let row = AlphaPaperSettlementCsvRow {
            signal_time: "10:00:00".to_string(),
            settle_time: "10:10:00".to_string(),
            alpha: "R2S-HQ".to_string(),
            direction: "偏空".to_string(),
            grade: "A".to_string(),
            score: 88,
            entry_price: 100.0,
            settle_price: 99.0,
            return_bps: 100.0,
            outcome: "WIN".to_string(),
            win: true,
            scan_minute: 3,
            expectancy_r: 0.24,
            win_rate_at_signal: 0.69,
            risk_bps: 12.0,
            payout_r: 0.8,
            max_hold_minutes: 10,
            kline_time: "10:00:00".to_string(),
            liquidity_time: "10:00:00".to_string(),
            liquidity_age_ms_at_signal: Some(120),
            period: "10m".to_string(),
            period_start_time: "10:00:00".to_string(),
            period_end_time: "10:10:00".to_string(),
            entry_reason: "reason".to_string(),
            decision_reasons: "decision".to_string(),
            signal_reasons: "signal".to_string(),
            alpha_blockers: "-".to_string(),
            liquidity_confirmed: true,
            liquidity_blockers: "-".to_string(),
            data_health: "Ready".to_string(),
            kline_structure: "Short:ShortContinuation".to_string(),
            kline_quality_score: 60,
            kline_position_in_range: Some(-0.24),
            supertrend_1m: "Short".to_string(),
            supertrend_5m: "Short".to_string(),
            pullback_summary: "pullback".to_string(),
            liquidity_summary: "liquidity".to_string(),
            feature_snapshot_json: "{}".to_string(),
            alpha_candidates_json: "[]".to_string(),
            liquidity_snapshot_json: "{}".to_string(),
            cumulative_samples: 1,
            cumulative_wins: 1,
            cumulative_win_rate: 1.0,
        };

        append_alpha_paper_settlement_csv(path.clone(), &row).expect("append csv");
        let contents = fs::read_to_string(&path).expect("read csv");
        let _ = fs::remove_file(&path);

        assert!(contents.starts_with("signal_time,settle_time,alpha"));
        assert!(!contents.contains("old_header"));
    }

    fn liquidity_snapshot(
        current_price: f64,
        data_confidence: DataConfidence,
        orderbook_status: OrderBookStatus,
        is_execution_grade: bool,
    ) -> LiquidityApiSnapshotV1 {
        let now = Utc::now();
        let map = LiquidityMap {
            status: LiquidityStatus::CandleOnly,
            orderbook_status,
            current_price,
            current_price_source: CurrentPriceSource::AggTradeLast,
            range_high: Some(current_price + 80.0),
            range_low: Some(current_price - 40.0),
            window_open: current_price,
            window_high: Some(current_price + 20.0),
            window_low: Some(current_price - 10.0),
            orderbook_summary: None,
            above: Vec::new(),
            below: Vec::new(),
            structure_profiles: Vec::new(),
            monitor: Some(MonitorSnapshot {
                data_confidence,
                orderbook_age_ms: Some(1_450),
                trade_flow: None,
                depth_bands: Vec::new(),
                depth_pressure: DepthPressure::Mixed,
                wall_events: Vec::new(),
            }),
        };
        LiquidityApiSnapshotV1 {
            schema_version: "v1".to_string(),
            generated_at: now,
            symbol: "BTCUSDT".to_string(),
            refresh_ms: 500,
            snapshot: LiquiditySnapshotPayloadV1 {
                monitor: map.monitor.clone(),
                high_signal: None,
                pinned_high_signal: None,
                high_signal_display_mode: HighSignalDisplayMode::None,
                orderbook_status,
                data_confidence,
                liquidity_map: map,
                latency: LiquidityLatencySnapshot {
                    depth: None,
                    agg_trade: None,
                    book_ticker: None,
                    freshest: None,
                    max_total_latency_ms: Some(450),
                    max_orderbook_age_ms: Some(1_450),
                    is_execution_grade,
                },
                market_clock: MarketClockSnapshot {
                    latest_exchange_event_time: Some(now),
                    latest_transaction_time: Some(now),
                    latest_local_received_at: Some(now),
                    engine_processed_at: now,
                    emitted_at: now,
                },
                signal_age_ms: None,
                is_execution_grade,
            },
        }
    }

    #[test]
    fn initialize_live_window_uses_futures_seed_when_available() {
        let config = Config::default();
        let mut buffer = RollingBuffer::new(10);
        buffer.push(candle(0, 100.0, 101.0));
        buffer.push(candle(60_000, 101.0, 102.0));
        let now = Utc
            .timestamp_millis_opt(120_000)
            .single()
            .expect("valid ts");

        let (live_window, warming_up) = initialize_live_window(&config, &buffer, now);

        assert!(!warming_up);
        assert_eq!(live_window.current_price, 102.0);
        assert_eq!(live_window.window_open, 100.0);
    }

    #[test]
    fn initialize_live_window_falls_back_when_seed_is_empty() {
        let config = Config::default();
        let buffer = RollingBuffer::new(10);
        let now = Utc
            .timestamp_millis_opt(120_000)
            .single()
            .expect("valid ts");

        let (live_window, warming_up) = initialize_live_window(&config, &buffer, now);

        assert!(warming_up);
        assert_eq!(live_window.current_price, 0.0);
        assert_eq!(live_window.window_open, 0.0);
        assert_eq!(live_window.minute_in_window, 2);
    }

    #[test]
    fn due_scan_key_triggers_on_realtime_bucket() {
        let config = Config::default();
        let now = Utc
            .timestamp_millis_opt(13 * 60_000 + 2_000)
            .single()
            .expect("valid ts");

        let key = due_scan_key(&config, None, now, 4);

        assert_eq!(key, Some(((13 * 60_000) / 5_000, 4)));
    }

    #[test]
    fn due_scan_key_triggers_any_minute_and_deduplicates_bucket() {
        let config = Config::default();
        let now = Utc
            .timestamp_millis_opt(13 * 60_000 + 2_000)
            .single()
            .expect("valid ts");
        let key = due_scan_key(&config, None, now, 4).expect("realtime scan should trigger");

        assert_eq!(due_scan_key(&config, Some(key), now, 4), None);
    }

    #[test]
    fn due_scan_key_allows_next_realtime_bucket_in_same_minute() {
        let config = Config::default();
        let first_tick = Utc
            .timestamp_millis_opt(13 * 60_000 + 5_000)
            .single()
            .expect("valid ts");
        let later_same_minute = Utc
            .timestamp_millis_opt(13 * 60_000 + 45_000)
            .single()
            .expect("valid ts");

        let key = due_scan_key(&config, None, first_tick, 3).expect("scan should trigger");

        assert!(due_scan_key(&config, Some(key), later_same_minute, 3).is_some());
    }

    #[test]
    fn market_stream_reconnect_starts_immediately_and_caps_short() {
        assert_eq!(market_stream_reconnect_delay_for_attempt(1), Duration::ZERO);
        assert_eq!(
            market_stream_reconnect_delay_for_attempt(2),
            Duration::from_secs(1)
        );
        assert_eq!(
            market_stream_reconnect_delay_for_attempt(3),
            Duration::from_secs(2)
        );
        assert_eq!(
            market_stream_reconnect_delay_for_attempt(4),
            Duration::from_secs(5)
        );
        assert_eq!(
            market_stream_reconnect_delay_for_attempt(20),
            Duration::from_secs(5)
        );
    }

    #[test]
    fn spot_market_stream_defaults_to_443_and_market_data_fallback() {
        let streams = vec!["btcusdt@kline_1m".to_string()];
        let urls = market_stream_urls(
            None,
            &[
                "wss://stream.binance.com:443",
                "wss://data-stream.binance.vision",
            ],
            &streams,
        );

        assert_eq!(
            urls,
            vec![
                "wss://stream.binance.com:443/stream?streams=btcusdt@kline_1m".to_string(),
                "wss://data-stream.binance.vision/stream?streams=btcusdt@kline_1m".to_string(),
            ]
        );
    }

    #[test]
    fn explicit_spot_market_stream_env_base_disables_fallback_rotation() {
        let streams = vec!["btcusdt@kline_1m".to_string()];
        let urls = market_stream_urls(
            Some("wss://stream.binance.com:9443".to_string()),
            &[
                "wss://stream.binance.com:443",
                "wss://data-stream.binance.vision",
            ],
            &streams,
        );

        assert_eq!(
            urls,
            vec!["wss://stream.binance.com:9443/stream?streams=btcusdt@kline_1m".to_string()]
        );
    }

    #[test]
    fn quiet_ticks_can_be_enabled_by_environment() {
        unsafe {
            std::env::set_var("QUIET_TICKS", "1");
        }
        assert!(quiet_ticks_enabled());
        unsafe {
            std::env::remove_var("QUIET_TICKS");
        }
        assert!(!quiet_ticks_enabled());
    }

    #[test]
    fn heartbeat_cn_reports_live_status_without_legacy_scan_hint() {
        let config = Config::default();
        let now = Utc
            .timestamp_millis_opt(12 * 60_000)
            .single()
            .expect("valid ts");
        let live_window = LiveWindowState {
            window_open: 63_600.0,
            current_price: 63_700.0,
            window_ret: 0.0015,
            window_cross_count: 1,
            minute_in_window: 2,
            last_update: now,
            price_last_update: now,
            price_source: Default::default(),
            liquidity_last_update: None,
        };
        let health = HealthStatus {
            futures_last_update: now,
            spot_last_update: now,
            oi_last_update: Some(now),
            warming_up: false,
            ws_reconnecting: false,
        };

        let text = format_strategy_heartbeat_cn(&config, &live_window, &health, now, None);

        assert!(text.contains("[保活]"));
        assert!(text.contains("策略运行中"));
        assert!(text.contains("第2分钟"));
        assert!(text.contains("当前价=63700.00"));
        assert!(text.contains("数据=就绪"));
        assert!(text.contains("实时Alpha"));
        assert!(text.contains("价格源=不可用"));
        assert!(text.contains("K线age=0s"));
        assert!(text.contains("价格age=0ms"));
        assert!(text.contains("盘口age=无"));
        assert!(!text.contains("行情age="));
        assert!(!text.contains("旧扫描点"));
        assert!(!text.contains("老扫描点"));
        assert!(!text.contains("下个"));
    }

    #[test]
    fn heartbeat_cn_reports_warmup_progress_and_estimated_minutes() {
        let config = Config::default();
        let now = Utc
            .timestamp_millis_opt(12 * 60_000)
            .single()
            .expect("valid ts");
        let live_window = LiveWindowState {
            window_open: 63_600.0,
            current_price: 63_700.0,
            window_ret: 0.0015,
            window_cross_count: 1,
            minute_in_window: 2,
            last_update: now,
            price_last_update: now,
            price_source: Default::default(),
            liquidity_last_update: None,
        };
        let health = HealthStatus {
            futures_last_update: now,
            spot_last_update: now,
            oi_last_update: Some(now),
            warming_up: true,
            ws_reconnecting: false,
        };
        let warmup = WarmupStatus {
            futures_1m_have: 20,
            futures_1m_required: futures_1m_warmup_required(&config),
            spot_1m_have: 40,
            spot_1m_required: spot_1m_warmup_required(&config),
        };

        let text = format_strategy_heartbeat_cn(&config, &live_window, &health, now, Some(&warmup));

        assert!(text.contains("数据=就绪"));
        assert!(text.contains("样本=合约1m 20/99, 现货1m 40/60, 预计约79分钟;不阻断"));
    }

    #[test]
    fn realtime_price_updates_from_liquidity_snapshot_independently_of_kline_clock() {
        let kline_time = Utc
            .timestamp_millis_opt(12 * 60_000)
            .single()
            .expect("valid ts");
        let mut live_window = LiveWindowState {
            window_open: 62_000.0,
            current_price: 62_100.0,
            window_ret: 62_100.0 / 62_000.0 - 1.0,
            window_cross_count: 0,
            minute_in_window: 2,
            last_update: kline_time,
            price_last_update: kline_time,
            price_source: Default::default(),
            liquidity_last_update: None,
        };
        let mut snapshot = high_confidence_liquidity_snapshot_with_entry_at(62_468.9);
        let snapshot_time = kline_time + chrono::Duration::seconds(60);
        snapshot.generated_at = snapshot_time;

        update_live_window_realtime_price(&mut live_window, &snapshot);

        assert_eq!(live_window.last_update, kline_time);
        assert_eq!(live_window.price_last_update, snapshot_time);
        assert_eq!(live_window.price_source, CurrentPriceSource::AggTradeLast);
        assert_eq!(live_window.liquidity_last_update, Some(snapshot_time));
        assert_eq!(live_window.current_price, 62_468.9);
    }

    #[test]
    fn alpha_registration_freshness_blocks_stale_price_or_liquidity() {
        let now = Utc::now();
        let fresh = LiveWindowState {
            window_open: 62_000.0,
            current_price: 62_100.0,
            window_ret: 0.0,
            window_cross_count: 0,
            minute_in_window: 2,
            last_update: now - chrono::Duration::seconds(30),
            price_last_update: now,
            price_source: CurrentPriceSource::AggTradeLast,
            liquidity_last_update: Some(now),
        };
        assert!(super::alpha_registration_freshness_blockers(&fresh).is_empty());

        let stale_price = LiveWindowState {
            price_last_update: now - chrono::Duration::seconds(3),
            ..fresh.clone()
        };
        assert!(
            super::alpha_registration_freshness_blockers(&stale_price)
                .iter()
                .any(|reason| reason.contains("价格age="))
        );

        let stale_liquidity = LiveWindowState {
            liquidity_last_update: Some(now - chrono::Duration::seconds(3)),
            ..fresh
        };
        assert!(
            super::alpha_registration_freshness_blockers(&stale_liquidity)
                .iter()
                .any(|reason| reason.contains("盘口age="))
        );
    }

    #[test]
    fn alpha_paper_registration_requires_confirmed_liquidity_and_blocks_long_chase() {
        let now = Utc::now();
        let mut live_window = LiveWindowState {
            window_open: 62_000.0,
            current_price: 62_100.0,
            window_ret: 0.0,
            window_cross_count: 0,
            minute_in_window: 2,
            last_update: now,
            price_last_update: now,
            price_source: CurrentPriceSource::AggTradeLast,
            liquidity_last_update: Some(now),
        };
        let mut decision = b_grade_decision();
        decision.features.kline_structure.position_in_range = Some(1.20);
        decision.alpha_decision =
            Some(test_alpha_decision(MarketDirection::Long, true, Vec::new()));

        let blockers = super::alpha_paper_registration_blockers(&decision, &live_window);
        assert!(
            blockers
                .iter()
                .any(|reason| reason.contains("禁止追高登记"))
        );

        decision.features.kline_structure.position_in_range = Some(0.55);
        decision.alpha_decision = Some(test_alpha_decision(
            MarketDirection::Long,
            false,
            vec!["CVD is counter to long alpha".to_string()],
        ));
        live_window.liquidity_last_update = Some(now);

        let blockers = super::alpha_paper_registration_blockers(&decision, &live_window);
        assert!(
            blockers
                .iter()
                .any(|reason| reason.contains("盘口确认未通过"))
        );

        decision.alpha_decision =
            Some(test_alpha_decision(MarketDirection::Long, true, Vec::new()));

        assert!(super::alpha_paper_registration_blockers(&decision, &live_window).is_empty());
    }

    #[test]
    fn warmup_required_matches_35k_strategy_inputs() {
        let config = Config::default();

        assert_eq!(futures_1m_warmup_required(&config), 99);
        assert_eq!(spot_1m_warmup_required(&config), 60);
        assert_eq!(
            WarmupStatus::from_lengths(&config, 99, 60),
            WarmupStatus {
                futures_1m_have: 99,
                futures_1m_required: 99,
                spot_1m_have: 60,
                spot_1m_required: 60,
            }
        );
    }

    #[test]
    fn rest_seed_keeps_only_recent_closed_candles_for_fast_startup() {
        let now = Utc.timestamp_millis_opt(5 * 60_000).single().unwrap();
        let candles = vec![
            candle_with_close_time(0, 60_000),
            candle_with_close_time(60_000, 120_000),
            candle_with_close_time(120_000, 180_000),
            candle_with_close_time(180_000, 240_000),
            candle_with_close_time(240_000, 360_000),
        ];

        let seed = closed_recent_seed(candles, 3, now);

        assert_eq!(
            seed.iter()
                .map(|candle| candle.open_time)
                .collect::<Vec<_>>(),
            vec![60_000, 120_000, 180_000]
        );
    }

    #[test]
    fn closed_stream_candle_replaces_same_open_time_instead_of_duplicating() {
        let mut buffer = RollingBuffer::new(4);
        push_closed_candle(&mut buffer, candle(0, 100.0, 101.0));
        push_closed_candle(&mut buffer, candle(60_000, 101.0, 102.0));
        push_closed_candle(&mut buffer, candle(60_000, 101.0, 103.0));
        push_closed_candle(&mut buffer, candle(120_000, 103.0, 104.0));

        let values = buffer.values();
        assert_eq!(values.len(), 3);
        assert_eq!(values[1].open_time, 60_000);
        assert_eq!(values[1].close, 103.0);
    }

    #[test]
    fn append_warmup_progress_reason_lists_required_candles_and_remaining_time() {
        let mut decision = b_grade_decision();
        decision.data_health = DataHealth::Ready;
        let warmup = WarmupStatus {
            futures_1m_have: 98,
            futures_1m_required: 99,
            spot_1m_have: 12,
            spot_1m_required: 60,
        };

        append_warmup_progress_reason(&mut decision, Some(&warmup));

        assert!(decision.reasons.iter().any(|reason| {
            reason.contains("样本提示：合约1m 98/99，现货1m 12/60，预计约48分钟；不阻断实时Alpha")
        }));
    }

    #[test]
    fn realtime_display_only_emits_a_tier_alpha_and_throttles_same_minute() {
        let mut last_idle_minute = None;
        let mut first_idle = b_grade_decision();
        first_idle.ts = 121_000;
        let mut second_idle_same_minute = b_grade_decision();
        second_idle_same_minute.ts = 145_000;
        let mut next_minute_idle = b_grade_decision();
        next_minute_idle.ts = 180_000;
        let mut alpha_hit_same_minute = b_grade_decision();
        alpha_hit_same_minute.ts = 150_000;
        alpha_hit_same_minute.alpha_decision = Some(crate::alpha::AlphaDecision::from_signal(
            crate::alpha::AlphaSignal {
                rule_id: crate::alpha::AlphaRuleId::R2lHqPbDeep,
                rule_label: crate::alpha::AlphaRuleId::R2lHqPbDeep.label().to_string(),
                direction: MarketDirection::Long,
                score: 92,
                expectancy_grade: crate::alpha::AlphaExpectancyGrade::S,
                win_rate: 0.714,
                expectancy_r: 0.297,
                risk_bps: 13.0,
                payout_r: 0.8,
                max_hold_minutes: 10,
                min_liquidity_score: 60,
                matched: true,
                reasons: vec!["test alpha hit".to_string()],
            },
        ));
        let mut b_tier_alpha = b_grade_decision();
        b_tier_alpha.ts = 240_000;
        b_tier_alpha.alpha_decision = Some(crate::alpha::AlphaDecision::from_signal(
            crate::alpha::AlphaSignal {
                rule_id: crate::alpha::AlphaRuleId::R2lPbDeep,
                rule_label: crate::alpha::AlphaRuleId::R2lPbDeep.label().to_string(),
                direction: MarketDirection::Long,
                score: 64,
                expectancy_grade: crate::alpha::AlphaExpectancyGrade::B,
                win_rate: 0.66,
                expectancy_r: 0.19,
                risk_bps: 12.0,
                payout_r: 0.8,
                max_hold_minutes: 10,
                min_liquidity_score: 60,
                matched: true,
                reasons: vec!["test b alpha".to_string()],
            },
        ));

        assert!(!should_emit_realtime_display(
            &first_idle,
            &mut last_idle_minute
        ));
        assert!(!should_emit_realtime_display(
            &second_idle_same_minute,
            &mut last_idle_minute
        ));
        assert!(should_emit_realtime_display(
            &alpha_hit_same_minute,
            &mut last_idle_minute
        ));
        assert!(!should_emit_realtime_display(
            &alpha_hit_same_minute,
            &mut last_idle_minute
        ));
        assert!(!should_emit_realtime_display(
            &next_minute_idle,
            &mut last_idle_minute
        ));
        assert!(!should_emit_realtime_display(
            &b_tier_alpha,
            &mut last_idle_minute
        ));

        let alpha_text = format_scan_decision_cn(&alpha_hit_same_minute);
        assert!(alpha_text.contains("机会\n  周期=10m | 方向=偏多"));
        assert!(alpha_text.contains("时间\n  结论="));
        assert!(alpha_text.contains("质量=S(92/100)"));
        assert!(alpha_text.contains("期望=+0.297R"));
        assert!(alpha_text.contains("执行\n  false"));
        assert!(alpha_text.contains("位置\n"));
        assert!(alpha_text.contains("盘口诊断=无快照"));
        assert!(!alpha_text.contains("实时胜率"));
        assert!(!alpha_text.contains("回测基准"));
        assert!(!alpha_text.contains("原因："));
    }

    #[test]
    fn realtime_alpha_path_does_not_generate_legacy_structure_without_alpha_match() {
        let config = Config::default();
        let mut decision = b_grade_decision();
        decision.alpha_candidates.clear();
        let live_window = LiveWindowState {
            window_open: 64_500.0,
            current_price: 64_520.0,
            window_ret: 0.0003,
            window_cross_count: 1,
            minute_in_window: 2,
            last_update: Utc::now(),
            price_last_update: Utc::now(),
            price_source: Default::default(),
            liquidity_last_update: None,
        };

        apply_liquidity_snapshot_to_decision(
            &config,
            &live_window,
            &mut decision,
            DataHealth::Ready,
            high_confidence_liquidity_snapshot_with_entry(),
        );

        assert!(decision.alpha_decision.is_none());
        assert!(decision.market_structure_context.is_none());
        let text = format_scan_decision_cn(&decision);
        assert!(text.contains("Alpha未命中"));
        assert!(!text.contains("[扫描结果]"));
        assert!(!text.contains("候选位置"));
        assert!(!text.contains("交易模板"));
    }

    #[test]
    fn scan_decision_cn_is_visible_without_tracing_logs() {
        let text = format_scan_decision_cn(&MarketDecision {
            ts: 1,
            window_start: 0,
            scan_minute: 3,
            data_health: DataHealth::Ready,
            grade: MarketGrade::C,
            state: MarketState::Chop,
            direction: MarketDirection::Range,
            advice: MarketAdvice::NoTrade,
            severity: AlertSeverity::Warning,
            score: 40,
            oi_state: OiState::Healthy,
            reasons: vec!["盘口低可信，只允许观察".into()],
            alpha_decision: None,
            alpha_candidates: Vec::new(),
            market_structure_context: None,
            liquidity_context: None,
            features: FeatureSnapshot::default(),
        });

        assert!(text.contains("[实时观察] 第3分钟"));
        assert!(text.contains("Alpha未命中"));
        assert!(text.contains("行情噪音存在，持续过滤中"));
        assert!(text.contains("执行=false"));
        assert!(!text.contains("10分钟结论"));
        assert!(!text.contains("主策略="));
        assert!(!text.contains("原因："));
        assert!(!text.contains("盘口低可信，只允许观察"));
    }

    #[test]
    fn scan_decision_cn_hides_key_levels_below_b_grade() {
        let mut decision = MarketDecision {
            ts: 1,
            window_start: 0,
            scan_minute: 5,
            data_health: DataHealth::Ready,
            grade: MarketGrade::C,
            state: MarketState::Chop,
            direction: MarketDirection::Range,
            advice: MarketAdvice::NoTrade,
            severity: AlertSeverity::Warning,
            score: 45,
            oi_state: OiState::Healthy,
            reasons: vec!["质量不足".into()],
            alpha_decision: None,
            alpha_candidates: Vec::new(),
            market_structure_context: Some(crate::market_structure::MarketStructureContext {
                setup_type: crate::market_structure::SetupType::UpperSweepFailureShort,
                phase: crate::market_structure::MarketStructurePhase::ObserveTrigger,
                trigger_level: Some(63_500.0),
                confirmation_level: Some(63_450.0),
                entry_zone: Some(crate::market_structure::PriceZone {
                    low: 63_400.0,
                    high: 63_450.0,
                }),
                invalidation_level: Some(63_560.0),
                first_target: Some(63_200.0),
                safety_buffer_grade: crate::market_structure::SafetyBufferGrade::C,
                liquidity_reason: "只观察".to_string(),
                execution_allowed: false,
            }),
            liquidity_context: Some(high_confidence_liquidity_snapshot_with_entry()),
            features: FeatureSnapshot::default(),
        };
        decision
            .liquidity_context
            .as_mut()
            .and_then(|snapshot| snapshot.snapshot.liquidity_map.monitor.as_mut())
            .expect("monitor")
            .trade_flow = Some(crate::liquidity::domain::types::TradeFlowSummary {
            price_change_10s_bps: Some(1.0),
            price_change_60s_bps: Some(3.0),
            cvd_delta_10s: 2.0,
            cvd_delta_60s: 5.0,
            cvd_trend: crate::liquidity::domain::types::CvdTrend::Up,
            price_volume_relation: crate::liquidity::domain::types::PriceVolumeRelation::Consistent,
            window_10s: crate::liquidity::domain::types::TradeWindowFlow {
                aggressive_buy_qty: 3.0,
                aggressive_sell_qty: 1.0,
                net_qty: 2.0,
            },
            window_60s: crate::liquidity::domain::types::TradeWindowFlow {
                aggressive_buy_qty: 8.0,
                aggressive_sell_qty: 3.0,
                net_qty: 5.0,
            },
        });

        let text = format_scan_decision_cn(&decision);

        assert!(text.contains("[实时观察]"));
        assert!(text.contains("Alpha未命中"));
        assert!(text.contains("行情噪音存在，持续过滤中"));
        assert!(text.contains("执行=false"));
        assert!(!text.contains("10分钟结论"));
        assert!(!text.contains("结构观察："));
        assert!(!text.contains("交易位置："));
        assert!(!text.contains("候选位置："));
        assert!(!text.contains("触发位=63500.00"));
        assert!(!text.contains("盘口诊断="));
        assert!(!text.contains("旧结构="));
        assert!(!text.contains("原因："));
    }

    #[test]
    fn c_grade_waiting_for_high_confidence_reports_grade_gate_first() {
        let text = format_legacy_decision_cn_for_test(&MarketDecision {
            ts: 1,
            window_start: 0,
            scan_minute: 3,
            data_health: DataHealth::Ready,
            grade: MarketGrade::C,
            state: MarketState::Chop,
            direction: MarketDirection::Range,
            advice: MarketAdvice::NoTrade,
            severity: AlertSeverity::Warning,
            score: 45,
            oi_state: OiState::Healthy,
            reasons: vec![
                "10m window up but 1m momentum is retracing".into(),
                "高可信盘口未就绪，跳过执行级分析".into(),
            ],
            alpha_decision: None,
            alpha_candidates: Vec::new(),
            market_structure_context: None,
            liquidity_context: None,
            features: FeatureSnapshot::default(),
        });

        assert!(text.contains("结构阶段=等级不足，未进入结构判断"));
        assert!(text.contains("卡点=等级不足"));
        assert!(text.contains("关键位点=仅A/B展示"));
        assert!(!text.contains("结构阶段=未接入"));
        assert!(!text.contains("结构阶段=等待高可信盘口"));
        assert!(!text.contains("关键位点=等待高可信盘口"));
        assert!(!text.contains("高可信盘口未就绪"));
    }

    #[test]
    fn low_grade_decision_does_not_add_high_confidence_wait_reason() {
        let mut decision = d_grade_decision();

        mark_waiting_for_high_confidence(&mut decision);

        assert!(
            !decision
                .reasons
                .iter()
                .any(|reason| reason.contains("高可信盘口未就绪"))
        );
        let text = format_legacy_decision_cn_for_test(&decision);
        assert!(text.contains("结构阶段=等级不足，未进入结构判断"));
        assert!(!text.contains("未接入"));
    }

    #[test]
    fn low_grade_realtime_liquidity_does_not_generate_structure_position() {
        let config = Config::default();
        let mut decision = d_grade_decision();
        let live_window = live_window_at(63_577.0);
        let snapshot = liquidity_snapshot(
            63_577.0,
            DataConfidence::Medium,
            OrderBookStatus::Ready,
            false,
        );

        apply_liquidity_snapshot_to_decision(
            &config,
            &live_window,
            &mut decision,
            DataHealth::Ready,
            snapshot,
        );

        assert!(decision.market_structure_context.is_none());
        assert!(decision.liquidity_context.is_some());
        assert!(
            !decision
                .reasons
                .iter()
                .any(|reason| reason.contains("候选位置已生成"))
        );
        assert!(
            !decision
                .reasons
                .iter()
                .any(|reason| reason.contains("结构观察"))
        );

        let text = format_legacy_decision_cn_for_test(&decision);
        assert!(text.contains("结构阶段=等级不足，未进入结构判断"));
        assert!(text.contains("关键位点=仅A/B展示"));
        assert!(text.contains("执行=false"));
        assert!(!text.contains("未接入"));
        assert!(!text.contains("结构观察："));
        assert!(!text.contains("候选位置："));
        assert!(!text.contains("候选位置已生成"));
    }

    #[test]
    fn low_confidence_liquidity_cannot_feed_strategy_structure() {
        assert!(!liquidity_snapshot_can_feed_strategy(
            DataConfidence::Low,
            OrderBookStatus::Ready,
            true,
            DataHealth::Ready,
        ));
        assert!(!liquidity_snapshot_can_feed_strategy(
            DataConfidence::High,
            OrderBookStatus::Stale,
            true,
            DataHealth::Ready,
        ));
        assert!(!liquidity_snapshot_can_feed_strategy(
            DataConfidence::High,
            OrderBookStatus::Ready,
            false,
            DataHealth::Ready,
        ));
        assert!(!liquidity_snapshot_can_feed_strategy(
            DataConfidence::Medium,
            OrderBookStatus::Ready,
            true,
            DataHealth::Ready,
        ));
    }

    #[test]
    fn high_confidence_requires_high_data_execution_grade_and_all_feeds() {
        let config = Config::default();
        let high = high_confidence_liquidity_snapshot_with_entry();

        assert!(high_confidence_snapshot_can_feed_strategy(
            &config,
            &high,
            DataHealth::Ready
        ));

        let mut missing_book_ticker = high.clone();
        missing_book_ticker.snapshot.latency.book_ticker = None;
        assert!(!high_confidence_snapshot_can_feed_strategy(
            &config,
            &missing_book_ticker,
            DataHealth::Ready
        ));

        let mut medium = high;
        medium.snapshot.data_confidence = DataConfidence::Medium;
        assert!(!high_confidence_snapshot_can_feed_strategy(
            &config,
            &medium,
            DataHealth::Ready
        ));
    }

    #[test]
    fn high_confidence_requires_each_feed_total_latency() {
        let config = Config::default();
        let mut snapshot = high_confidence_liquidity_snapshot_with_entry();
        snapshot
            .snapshot
            .latency
            .depth
            .as_mut()
            .expect("depth feed")
            .total_latency_ms = None;

        assert!(!high_confidence_snapshot_can_feed_strategy(
            &config,
            &snapshot,
            DataHealth::Ready
        ));

        let diagnostics = liquidity_readiness_diagnostics(
            &config,
            DataHealth::Ready,
            Duration::ZERO,
            1,
            Some(&snapshot),
            None,
        );

        assert!(diagnostics.missing_feeds.contains(&"depth".to_string()));
        assert!(
            diagnostics
                .blockers
                .contains(&"missing_feed:depth".to_string())
        );

        let mut stale_depth = high_confidence_liquidity_snapshot_with_entry();
        stale_depth
            .snapshot
            .latency
            .depth
            .as_mut()
            .expect("depth feed")
            .total_latency_ms = Some(config.liquidity.max_signal_latency_ms + 1);
        assert!(!high_confidence_snapshot_can_feed_strategy(
            &config,
            &stale_depth,
            DataHealth::Ready
        ));
    }

    #[test]
    fn b_grade_non_execution_liquidity_no_longer_generates_legacy_candidate_position() {
        let config = Config::default();
        let mut decision = b_grade_decision();
        let snapshot = liquidity_snapshot(
            63_577.0,
            DataConfidence::Medium,
            OrderBookStatus::Ready,
            false,
        );

        apply_liquidity_snapshot_to_decision(
            &config,
            &live_window_at(63_577.0),
            &mut decision,
            DataHealth::Ready,
            snapshot,
        );

        assert!(decision.alpha_decision.is_none());
        assert!(decision.market_structure_context.is_none());
        assert_eq!(decision.advice, MarketAdvice::SmallSize);

        let text = format_scan_decision_cn(&decision);
        assert!(text.contains("Alpha未命中"));
        assert!(!text.contains("候选位置：触发位="));
        assert!(!text.contains("[扫描结果]"));
    }

    #[test]
    fn liquidity_readiness_diagnostics_include_scan_decision_context() {
        let config = Config::default();
        let snapshot =
            liquidity_snapshot(63_577.0, DataConfidence::Low, OrderBookStatus::Stale, false);
        let mut decision = b_grade_decision();
        decision.reasons = vec![
            "1m/5m trend alignment is weak".to_string(),
            "fakeout rate is high".to_string(),
        ];
        mark_waiting_for_high_confidence(&mut decision);

        let diagnostics = liquidity_readiness_diagnostics_with_decision(
            liquidity_readiness_diagnostics(
                &config,
                DataHealth::WarmingUp,
                Duration::from_secs(5),
                50,
                Some(&snapshot),
                None,
            ),
            &decision,
        );

        assert_eq!(diagnostics.scan_minute, Some(3));
        assert_eq!(diagnostics.grade, Some(MarketGrade::B));
        assert_eq!(diagnostics.score, Some(60));
        assert!(
            diagnostics
                .blockers
                .contains(&"orderbook_not_ready:Stale".to_string())
        );
        assert!(
            diagnostics
                .decision_reasons
                .contains(&"1m/5m trend alignment is weak".to_string())
        );
        assert!(
            diagnostics
                .decision_reasons
                .contains(&"高可信盘口未就绪，跳过执行级分析".to_string())
        );
    }

    #[test]
    fn b_grade_low_confidence_liquidity_does_not_generate_legacy_candidate() {
        let config = Config::default();
        let mut decision = b_grade_decision();
        let live_window = live_window_at(63_577.0);
        let liquidity_snapshot =
            liquidity_snapshot(63_577.0, DataConfidence::Low, OrderBookStatus::Stale, false);

        apply_liquidity_snapshot_to_decision(
            &config,
            &live_window,
            &mut decision,
            DataHealth::Ready,
            liquidity_snapshot,
        );

        let text = format_scan_decision_cn(&decision);

        assert_eq!(decision.advice, MarketAdvice::SmallSize);
        assert!(decision.alpha_decision.is_none());
        assert!(decision.market_structure_context.is_none());
        assert!(text.contains("Alpha未命中"));
        assert!(!text.contains("候选位置：触发位="));
        assert!(!text.contains("盘口缺depth/aggTrade/bookTicker"));
    }

    #[test]
    fn high_confidence_liquidity_with_warming_data_does_not_output_legacy_candidate_position() {
        let config = Config::default();
        let mut decision = b_grade_decision();
        decision.data_health = DataHealth::WarmingUp;
        let live_window = live_window_at(63_577.0);
        let liquidity_snapshot = high_confidence_liquidity_snapshot_with_entry();

        apply_liquidity_snapshot_to_decision(
            &config,
            &live_window,
            &mut decision,
            DataHealth::WarmingUp,
            liquidity_snapshot,
        );

        let text = format_scan_decision_cn(&decision);

        assert_eq!(decision.advice, MarketAdvice::SmallSize);
        assert!(decision.alpha_decision.is_none());
        assert!(decision.market_structure_context.is_none());
        assert!(text.contains("Alpha未命中"));
        assert!(!text.contains("候选位置：触发位="));
        assert!(!text.contains("缺失数据：策略K线/现货确认预热"));
    }

    #[test]
    fn high_confidence_liquidity_with_stale_data_reports_market_data_expired() {
        let config = Config::default();
        let mut decision = b_grade_decision();
        decision.data_health = DataHealth::Stale;
        let live_window = live_window_at(63_577.0);
        let liquidity_snapshot = high_confidence_liquidity_snapshot_with_entry();

        apply_liquidity_snapshot_to_decision(
            &config,
            &live_window,
            &mut decision,
            DataHealth::Stale,
            liquidity_snapshot,
        );

        let text = format_scan_decision_cn(&decision);

        assert_eq!(decision.advice, MarketAdvice::SmallSize);
        assert!(decision.market_structure_context.is_none());
        assert!(text.contains("Alpha未命中"));
        assert!(!text.contains("结构阶段=等待策略数据就绪"));
        assert!(!text.contains("缺失数据：策略行情过期"));
    }

    #[test]
    fn realtime_mode_disables_observation_latch_by_default() {
        let config = Config::default();
        assert_eq!(config.liquidity.observation_latch_secs, 0);
    }

    #[test]
    fn realtime_fallback_snapshot_does_not_generate_legacy_candidate_without_alpha() {
        let config = Config::default();
        let mut decision = b_grade_decision();
        let live_window = live_window_at(63_577.0);
        let current_snapshot =
            liquidity_snapshot(63_577.0, DataConfidence::Low, OrderBookStatus::Ready, false);

        assert!(!apply_realtime_fallback_snapshot_to_decision(
            &config,
            &live_window,
            &mut decision,
            DataHealth::Ready,
            Some(current_snapshot),
        ));

        assert!(decision.alpha_decision.is_none());
        assert!(decision.market_structure_context.is_none());
        let text = format_scan_decision_cn(&decision);
        assert!(text.contains("Alpha未命中"));
        assert!(!text.contains("候选位置：触发位="));
        assert!(!text.contains("第一目标="));
    }

    #[test]
    fn readiness_diagnostics_separate_liquidity_readiness_from_data_health() {
        let config = Config::default();
        let snapshot = high_confidence_liquidity_snapshot_with_entry();

        let diagnostics = liquidity_readiness_diagnostics(
            &config,
            DataHealth::WarmingUp,
            Duration::from_secs(5),
            50,
            Some(&snapshot),
            None,
        );

        assert!(diagnostics.high_confidence_ready);
        assert!(
            diagnostics
                .blockers
                .contains(&"data_health_not_ready:WarmingUp".to_string())
        );
        assert!(diagnostics.missing_feeds.is_empty());
        assert_eq!(diagnostics.data_confidence, Some(DataConfidence::High));
        assert_eq!(diagnostics.orderbook_status, Some(OrderBookStatus::Ready));
        assert_eq!(diagnostics.snapshot_execution_grade, Some(true));
        assert_eq!(diagnostics.latency_execution_grade, Some(true));
    }

    #[test]
    fn readiness_diagnostics_marks_stale_book_ticker_as_missing_feed() {
        let config = Config::default();
        let mut snapshot = high_confidence_liquidity_snapshot_with_entry();
        snapshot.snapshot.is_execution_grade = false;
        snapshot.snapshot.latency.is_execution_grade = false;
        let stale_latency = config.liquidity.max_signal_latency_ms + 1;
        snapshot.snapshot.latency.max_total_latency_ms = Some(stale_latency);
        snapshot
            .snapshot
            .latency
            .book_ticker
            .as_mut()
            .expect("book ticker feed")
            .total_latency_ms = Some(stale_latency);

        let diagnostics = liquidity_readiness_diagnostics(
            &config,
            DataHealth::Ready,
            Duration::from_secs(5),
            50,
            Some(&snapshot),
            None,
        );

        assert!(!diagnostics.high_confidence_ready);
        assert!(
            diagnostics
                .missing_feeds
                .contains(&"book_ticker".to_string())
        );
        assert!(
            diagnostics
                .blockers
                .contains(&"missing_feed:book_ticker".to_string())
        );
        assert!(diagnostics.blockers.contains(&format!(
            "max_total_latency_exceeded:{}>{}",
            stale_latency, config.liquidity.max_signal_latency_ms
        )));
    }

    #[tokio::test]
    async fn waiting_for_high_confidence_skips_continuous_low_snapshots() {
        let config = Config::default();
        let low = liquidity_snapshot(63_577.0, DataConfidence::Low, OrderBookStatus::Stale, false);
        let mut snapshots = VecDeque::from([low.clone(), low]);

        let result = wait_for_high_confidence_snapshot(
            &config,
            DataHealth::Ready,
            Duration::from_millis(1),
            Duration::from_millis(1),
            || std::future::ready(Ok(snapshots.pop_front())),
        )
        .await
        .expect("wait should not error");

        assert!(result.snapshot.is_none());
        assert!(result.last_snapshot.is_some());
        assert!(!result.diagnostics.high_confidence_ready);
        assert_eq!(result.diagnostics.poll_count, 1);
        assert!(
            result
                .diagnostics
                .blockers
                .contains(&"data_confidence_not_high:Low".to_string())
        );
        assert!(
            result
                .diagnostics
                .blockers
                .contains(&"orderbook_not_ready:Stale".to_string())
        );
    }

    #[tokio::test]
    async fn waiting_for_high_confidence_uses_second_ready_snapshot() {
        let config = Config::default();
        let low = liquidity_snapshot(63_577.0, DataConfidence::Low, OrderBookStatus::Stale, false);
        let high = high_confidence_liquidity_snapshot_with_entry();
        let mut snapshots = VecDeque::from([low, high]);

        let result = wait_for_high_confidence_snapshot(
            &config,
            DataHealth::Ready,
            Duration::from_millis(5),
            Duration::from_millis(1),
            || std::future::ready(Ok(snapshots.pop_front())),
        )
        .await
        .expect("wait should not error");
        assert!(result.diagnostics.high_confidence_ready);
        let snapshot = result.snapshot.expect("second snapshot should be accepted");

        let mut decision = b_grade_decision();
        let live_window = live_window_at(99_120.0);
        apply_liquidity_snapshot_to_decision(
            &config,
            &live_window,
            &mut decision,
            DataHealth::Ready,
            snapshot,
        );

        assert!(decision.alpha_decision.is_none());
        assert!(decision.market_structure_context.is_none());
    }

    #[tokio::test]
    async fn waiting_for_high_confidence_times_out_stuck_fetch() {
        let config = Config::default();
        let started = std::time::Instant::now();

        let result = wait_for_high_confidence_snapshot(
            &config,
            DataHealth::Ready,
            Duration::from_millis(5),
            Duration::from_millis(1),
            || async {
                tokio::time::sleep(Duration::from_secs(60)).await;
                Ok(None)
            },
        )
        .await
        .expect("stuck fetch should be treated as not ready");

        assert!(result.snapshot.is_none());
        assert!(started.elapsed() < Duration::from_millis(250));
        assert!(
            result
                .diagnostics
                .blockers
                .iter()
                .any(|blocker| blocker.contains("liquidity_fetch_timeout"))
        );
    }

    #[test]
    fn b_grade_high_confidence_entry_no_longer_uses_legacy_candidate_execution() {
        let config = Config::default();
        let mut decision = b_grade_decision();
        decision.features.kline_structure = KlineStructureSnapshot {
            ready: true,
            bias: KlineStructureBias::Long,
            setup: KlineStructureSetup::LongSweepReclaim,
            range_high_35: Some(99_700.0),
            range_low_35: Some(99_000.0),
            mid_35: Some(99_350.0),
            position_in_range: Some(0.65),
            quality_score: 75,
            sweep_reclaim: true,
        };

        apply_liquidity_snapshot_to_decision(
            &config,
            &live_window_at(99_030.0),
            &mut decision,
            DataHealth::Ready,
            high_confidence_liquidity_snapshot_with_entry_at(99_030.0),
        );

        assert!(decision.alpha_decision.is_none());
        assert!(decision.market_structure_context.is_none());
        assert!(
            !decision
                .reasons
                .iter()
                .any(|reason| reason.contains("B级仅候选"))
        );
        let text = format_scan_decision_cn(&decision);
        assert!(text.contains("Alpha未命中"));
        assert!(!text.contains("候选位置：触发位="));
    }

    #[test]
    fn a_minus_high_confidence_entry_can_execute_when_structure_agrees() {
        let config = Config::default();
        let mut decision = a_minus_decision_with_35k_bias(KlineStructureBias::Long);

        apply_liquidity_snapshot_to_decision(
            &config,
            &live_window_at(99_030.0),
            &mut decision,
            DataHealth::Ready,
            high_confidence_liquidity_snapshot_with_entry_at(99_030.0),
        );

        assert!(decision.alpha_decision.is_none());
        assert!(decision.market_structure_context.is_none());
        assert_eq!(decision.advice, MarketAdvice::SmallSize);
        let text = format_scan_decision_cn(&decision);
        assert!(text.contains("Alpha未命中"));
        assert!(!text.contains("执行结论=可执行"));
        assert!(!text.contains("交易位置：触发位="));
    }

    #[test]
    fn a_minus_high_confidence_entry_blocks_when_35k_structure_conflicts() {
        let config = Config::default();
        let mut decision = a_minus_decision_with_35k_bias(KlineStructureBias::Long);
        decision.features.kline_structure.bias = KlineStructureBias::Short;
        decision.features.kline_structure.setup = KlineStructureSetup::ShortSweepRejection;
        decision.reasons = vec!["35K structure bias short".into()];

        apply_liquidity_snapshot_to_decision(
            &config,
            &live_window_at(99_120.0),
            &mut decision,
            DataHealth::Ready,
            high_confidence_liquidity_snapshot_with_entry(),
        );

        assert!(decision.alpha_decision.is_none());
        assert!(decision.market_structure_context.is_none());
        assert_eq!(decision.advice, MarketAdvice::SmallSize);
        let text = format_scan_decision_cn(&decision);
        assert!(text.contains("Alpha未命中"));
        assert!(!text.contains("35K结构冲突"));
        assert!(!text.contains("候选位置：触发位="));
    }

    #[test]
    fn short_decision_never_displays_long_candidate_target_above_price() {
        let config = Config::default();
        let mut decision = a_minus_decision_with_35k_bias(KlineStructureBias::Short);

        apply_liquidity_snapshot_to_decision(
            &config,
            &live_window_at(99_120.0),
            &mut decision,
            DataHealth::Ready,
            high_confidence_liquidity_snapshot_with_entry(),
        );

        assert!(decision.alpha_decision.is_none());
        assert!(decision.market_structure_context.is_none());
        let text = format_scan_decision_cn(&decision);
        assert!(text.contains("Alpha未命中"));
        assert!(!text.contains("第一目标="));
    }

    #[test]
    fn scan_decision_cn_shows_trade_location_fields() {
        let text = format_legacy_decision_cn_for_test(&MarketDecision {
            ts: 1,
            window_start: 0,
            scan_minute: 5,
            data_health: DataHealth::Ready,
            grade: MarketGrade::A,
            state: MarketState::LiquiditySweep,
            direction: MarketDirection::Long,
            advice: MarketAdvice::AllowTrade,
            severity: AlertSeverity::Info,
            score: 82,
            oi_state: OiState::Healthy,
            reasons: vec!["下沿扫流动性失败，重新站回区间".into()],
            alpha_decision: None,
            alpha_candidates: Vec::new(),
            market_structure_context: Some(crate::market_structure::MarketStructureContext {
                setup_type: crate::market_structure::SetupType::LowerSweepFailureLong,
                phase: crate::market_structure::MarketStructurePhase::EntryWindowOpen,
                trigger_level: Some(63_250.0),
                confirmation_level: Some(63_280.0),
                entry_zone: Some(crate::market_structure::PriceZone {
                    low: 63_280.0,
                    high: 63_340.0,
                }),
                invalidation_level: Some(63_210.0),
                first_target: Some(63_470.0),
                safety_buffer_grade: crate::market_structure::SafetyBufferGrade::A,
                liquidity_reason: "下方卖侧流动性已扫，买墙吸收确认".to_string(),
                execution_allowed: true,
            }),
            liquidity_context: None,
            features: FeatureSnapshot::default(),
        });

        assert!(text.contains("交易模板=下扫失败做多"));
        assert!(text.contains("触发位=63250.00"));
        assert!(text.contains("确认位=63280.00"));
        assert!(text.contains("开仓区=63280.00-63340.00"));
        assert!(text.contains("失效位=63210.00"));
        assert!(text.contains("第一目标=63470.00"));
        assert!(text.contains("流动性=下方卖侧流动性已扫，买墙吸收确认"));
    }

    #[test]
    fn scan_decision_cn_reports_safety_buffer_before_generic_candidate_blocker() {
        let text = format_legacy_decision_cn_for_test(&MarketDecision {
            ts: 1,
            window_start: 0,
            scan_minute: 0,
            data_health: DataHealth::Ready,
            grade: MarketGrade::AMinus,
            state: MarketState::TrendDown,
            direction: MarketDirection::Short,
            advice: MarketAdvice::NoTrade,
            severity: AlertSeverity::Warning,
            score: 75,
            oi_state: OiState::Healthy,
            reasons: vec!["10m window down with 5m confirmation".into()],
            alpha_decision: None,
            alpha_candidates: Vec::new(),
            market_structure_context: Some(crate::market_structure::MarketStructureContext {
                setup_type: crate::market_structure::SetupType::UpperSweepFailureShort,
                phase: crate::market_structure::MarketStructurePhase::ObserveTrigger,
                trigger_level: Some(63_857.50),
                confirmation_level: Some(63_825.62),
                entry_zone: Some(crate::market_structure::PriceZone {
                    low: 63_761.85,
                    high: 63_857.50,
                }),
                invalidation_level: Some(63_908.51),
                first_target: Some(63_730.00),
                safety_buffer_grade: crate::market_structure::SafetyBufferGrade::C,
                liquidity_reason: "候选位置：关键位未完成成交/盘口确认，只生成计划，不开放执行"
                    .to_string(),
                execution_allowed: false,
            }),
            liquidity_context: None,
            features: FeatureSnapshot::default(),
        });

        assert!(text.contains("交易模板=上扫失败做空 | 安全垫=C | 执行=false"));
        assert!(text.contains("卡点=安全垫不足"));
        assert!(!text.contains("卡点=候选计划，等待成交/盘口确认"));
    }

    #[test]
    fn scan_decision_cn_displays_a_minus_label_and_key_levels() {
        let text = format_legacy_decision_cn_for_test(&MarketDecision {
            ts: 1,
            window_start: 0,
            scan_minute: 0,
            data_health: DataHealth::Ready,
            grade: MarketGrade::AMinus,
            state: MarketState::TrendUp,
            direction: MarketDirection::Long,
            advice: MarketAdvice::SmallSize,
            severity: AlertSeverity::Info,
            score: 75,
            oi_state: OiState::Healthy,
            reasons: vec!["A- 小仓试探；等待执行确认".into()],
            alpha_decision: None,
            alpha_candidates: Vec::new(),
            market_structure_context: Some(crate::market_structure::MarketStructureContext {
                setup_type: crate::market_structure::SetupType::None,
                phase: crate::market_structure::MarketStructurePhase::ObserveTrigger,
                trigger_level: Some(64_450.10),
                confirmation_level: None,
                entry_zone: None,
                invalidation_level: None,
                first_target: None,
                safety_buffer_grade: crate::market_structure::SafetyBufferGrade::C,
                liquidity_reason: "关键位未完成确认，触发只观察".to_string(),
                execution_allowed: false,
            }),
            liquidity_context: None,
            features: FeatureSnapshot::default(),
        });

        assert!(text.contains("等级=A-"));
        assert!(text.contains("卡点=只到触发位，确认位/开仓区未形成"));
        assert!(text.contains("观察位置：触发位=64450.10"));
        assert!(text.contains("执行位置=未生成"));
        assert!(!text.contains("交易位置：触发位=64450.10"));
        assert!(text.contains("执行=false"));
    }

    #[test]
    fn scan_decision_cn_marks_unformed_b_grade_levels_explicitly() {
        let text = format_legacy_decision_cn_for_test(&MarketDecision {
            ts: 1,
            window_start: 0,
            scan_minute: 5,
            data_health: DataHealth::Ready,
            grade: MarketGrade::B,
            state: MarketState::TrendDown,
            direction: MarketDirection::Short,
            advice: MarketAdvice::NoTrade,
            severity: AlertSeverity::Warning,
            score: 60,
            oi_state: OiState::Healthy,
            reasons: vec!["fakeout rate is high".into()],
            alpha_decision: None,
            alpha_candidates: Vec::new(),
            market_structure_context: Some(crate::market_structure::MarketStructureContext {
                setup_type: crate::market_structure::SetupType::None,
                phase: crate::market_structure::MarketStructurePhase::ObserveTrigger,
                trigger_level: Some(63_594.90),
                confirmation_level: None,
                entry_zone: None,
                invalidation_level: None,
                first_target: None,
                safety_buffer_grade: crate::market_structure::SafetyBufferGrade::C,
                liquidity_reason: "关键位未完成确认，触发只观察".to_string(),
                execution_allowed: false,
            }),
            liquidity_context: None,
            features: FeatureSnapshot::default(),
        });

        assert!(text.contains("观察位置：触发位=63594.90"));
        assert!(text.contains("执行位置=未生成"));
        assert!(!text.contains("交易位置：触发位=63594.90"));
        assert!(text.contains("卡点=只到触发位，确认位/开仓区未形成"));
        assert!(text.contains("确认位=等待确认"));
        assert!(text.contains("开仓区=未开放"));
        assert!(text.contains("失效位=未形成"));
        assert!(text.contains("第一目标=未形成"));
    }

    #[test]
    fn realtime_alpha_display_hides_legacy_candidate_positions_when_alpha_misses() {
        let mut decision = b_grade_decision();
        decision.market_structure_context = Some(crate::market_structure::MarketStructureContext {
            setup_type: crate::market_structure::SetupType::LowerSweepFailureLong,
            phase: crate::market_structure::MarketStructurePhase::ObserveTrigger,
            trigger_level: Some(64_502.90),
            confirmation_level: Some(64_535.15),
            entry_zone: Some(crate::market_structure::PriceZone {
                low: 64_502.90,
                high: 64_599.66,
            }),
            invalidation_level: Some(64_451.30),
            first_target: Some(64_577.00),
            safety_buffer_grade: crate::market_structure::SafetyBufferGrade::C,
            liquidity_reason: "候选位置：关键位未完成成交/盘口确认，只生成计划，不开放执行"
                .to_string(),
            execution_allowed: false,
        });
        decision.liquidity_context = Some(high_confidence_liquidity_snapshot_with_entry());

        let text = format_scan_decision_cn(&decision);

        assert!(text.contains("[实时观察]"));
        assert!(text.contains("Alpha未命中"));
        assert!(text.contains("行情噪音存在，持续过滤中"));
        assert!(!text.contains("背景评分="));
        assert!(!text.contains("旧结构="));
        assert!(!text.contains("盘口诊断="));
        assert!(!text.contains("候选位置：触发位="));
        assert!(!text.contains("交易模板="));
        assert!(!text.contains("开仓区=64502.90-64599.66"));
    }

    #[test]
    fn concise_error_strips_rustls_documentation_urls() {
        let err = anyhow::anyhow!(
            "websocket read failed: IO error: peer closed connection: https://docs.rs/rustls/latest/rustls/manual"
        );

        let text = concise_error(&err);

        assert!(text.contains("websocket read failed"));
        assert!(!text.contains("https://docs.rs"));
    }

    #[test]
    fn concise_error_keeps_underlying_connection_cause() {
        let err = anyhow::anyhow!("connection refused")
            .context("transport error")
            .context("failed to connect websocket");

        let text = concise_error(&err);

        assert!(text.contains("failed to connect websocket"));
        assert!(text.contains("transport error"));
        assert!(text.contains("connection refused"));
    }
}
