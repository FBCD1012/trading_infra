use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use axum::{Json, Router, extract::State, response::IntoResponse, routing::get};
use chrono::Utc;
use trading_system::{
    config::{Config, CrowdEntryJointPathMode},
    crowd_entry::recorder::CrowdEntryOutputLayout,
    liquidity::{
        domain::types::{
            CurrentPriceSource, CvdTrend, DataConfidence, DepthBandTrend, DepthPressure,
            LiquidityMap, LiquidityStatus, MonitorSnapshot, MultiWindowFlowState, OrderBookStatus,
            PriceVolumeRelation, TradeFlowSummary, TradeWindowFlow,
        },
        service::{
            AggTradeSnapshot, HighSignalDisplayMode, LiquidityApiEventPayloadV1,
            LiquidityApiEventV1, LiquidityApiSnapshotV1, LiquidityEventKind,
            LiquidityLatencySnapshot, LiquidityServiceHealthV1, LiquiditySnapshotPayloadV1,
            MarketClockSnapshot,
        },
    },
};

#[test]
fn dual_shadow_output_layout_owns_versioned_files() {
    let output = temp_output_dir().join("dual-shadow-layout");
    let layout = CrowdEntryOutputLayout::resolve(&output, &Config::default()).unwrap();

    assert_eq!(
        layout.dual_shadow_evaluations_csv.file_name().unwrap(),
        "dual_shadow_evaluations_v1.csv"
    );
    assert_eq!(
        layout.dual_shadow_first_ready_csv.file_name().unwrap(),
        "dual_shadow_first_ready_v1.csv"
    );
    assert_eq!(
        layout.dual_shadow_comparisons_csv.file_name().unwrap(),
        "dual_shadow_comparisons_v1.csv"
    );
    assert_eq!(
        layout.dual_shadow_settlements_csv.file_name().unwrap(),
        "dual_shadow_settlements_v1.csv"
    );
    assert_eq!(
        layout.dual_shadow_runtime_state_json.file_name().unwrap(),
        "dual_shadow_runtime_state_v1.json"
    );
}

#[derive(Default)]
struct RequestCounts {
    health: AtomicUsize,
    snapshot: AtomicUsize,
    events: AtomicUsize,
    oi: AtomicUsize,
}

#[derive(Clone)]
struct FakeState {
    health: LiquidityServiceHealthV1,
    oi_time_ms: i64,
    counts: Arc<RequestCounts>,
}

struct ChildGuard(Child);

impl Drop for ChildGuard {
    fn drop(&mut self) {
        if self.0.try_wait().ok().flatten().is_none() {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
}

fn healthy(now: chrono::DateTime<Utc>) -> LiquidityServiceHealthV1 {
    LiquidityServiceHealthV1 {
        symbol: "BTCUSDT".to_owned(),
        refresh_ms: 100,
        engine_started_at: now,
        feeds_connected: vec![
            "depth".to_owned(),
            "agg_trade".to_owned(),
            "book_ticker".to_owned(),
        ],
        high_confidence_ready: true,
        missing_feeds: Vec::new(),
        latest_orderbook_status: OrderBookStatus::Ready,
        latest_data_confidence: DataConfidence::High,
        latest_execution_grade: true,
        max_total_latency_ms: Some(20),
        max_orderbook_age_ms: Some(20),
        last_depth_age_ms: Some(20),
        last_agg_trade_age_ms: Some(20),
        last_book_ticker_age_ms: Some(20),
        liquidation_feed_observed: true,
        liquidation_feed_fresh: true,
        last_liquidation_age_ms: Some(20),
        liquidation_status_reason: "fresh".to_owned(),
        trade_flow_ready: true,
        realized_volatility_ready: true,
        realized_volatility: Default::default(),
        depth_pressure_ready: true,
        book_ticker_ready: true,
        open_interest_contract_version:
            trading_system::open_interest::OPEN_INTEREST_CONTRACT_VERSION,
        open_interest_availability:
            trading_system::open_interest::OpenInterestAvailabilityV1::Unavailable,
        open_interest_observed: false,
        open_interest_fresh: false,
        open_interest_age_ms: None,
        open_interest_last_error: None,
        open_interest_last_error_kind: None,
        open_interest_last_attempt_at: None,
        open_interest_last_success_at: None,
        open_interest_last_refresh_latency_ms: None,
        open_interest_last_attempts: 0,
        open_interest_consecutive_failures: 0,
    }
}

fn snapshot(
    generated_at: chrono::DateTime<Utc>,
    price: f64,
    trade_id: u64,
) -> LiquidityApiSnapshotV1 {
    let recent_agg_trades = (0_u64..24)
        .map(|offset| {
            let age_ms = i64::try_from(24 - offset).unwrap() * 1_500;
            let signed_step = i64::try_from(offset).unwrap() - 12;
            AggTradeSnapshot {
                aggregate_trade_id: Some(trade_id * 100 + offset),
                ts: generated_at - chrono::Duration::milliseconds(age_ms),
                price: price + signed_step as f64 * 0.25,
                quantity: 1.0 + (offset % 4) as f64 * 0.25,
                aggressive_buy: offset % 3 != 0,
                exchange_event_time: Some(generated_at - chrono::Duration::milliseconds(age_ms)),
                transaction_time: Some(generated_at - chrono::Duration::milliseconds(age_ms)),
                local_received_at: generated_at - chrono::Duration::milliseconds(age_ms),
            }
        })
        .collect();
    let flow = TradeFlowSummary {
        price_change_10s_bps: Some(3.0),
        price_change_60s_bps: Some(4.0),
        realized_volatility_60s_bps: Some(4.0),
        realized_volatility_180s_bps: Some(8.0),
        realized_volatility_600s_bps: Some(16.0),
        realized_volatility: Default::default(),
        window_10s: TradeWindowFlow {
            aggressive_buy_qty: 30.0,
            aggressive_sell_qty: 2.0,
            net_qty: 28.0,
        },
        window_60s: TradeWindowFlow {
            aggressive_buy_qty: 90.0,
            aggressive_sell_qty: 60.0,
            net_qty: 30.0,
        },
        cvd_delta_10s: 20.0,
        cvd_delta_60s: 30.0,
        cvd_trend: CvdTrend::Up,
        price_volume_relation: PriceVolumeRelation::Consistent,
        flow_windows: Vec::new(),
        flow_decay_score: 0.0,
        multi_window_flow_state: MultiWindowFlowState::EffectiveImpulse,
    };
    let monitor = MonitorSnapshot {
        data_confidence: DataConfidence::High,
        orderbook_age_ms: Some(20),
        trade_flow: Some(flow),
        tick_volume_profile: None,
        volume_profiles: Vec::new(),
        liquidation_flow: None,
        estimated_liquidation_map: None,
        retail_crowding: None,
        depth_bands: vec![DepthBandTrend {
            band_bps: 5.0,
            bid_notional_usdt: 1_000_000.0,
            ask_notional_usdt: 800_000.0,
            bid_change_pct_30s: Some(3.0),
            ask_change_pct_30s: Some(-12.0),
        }],
        depth_pressure: DepthPressure::BuyStrengthening,
        wall_events: Vec::new(),
    };
    let map = LiquidityMap {
        status: LiquidityStatus::Ready,
        orderbook_status: OrderBookStatus::Ready,
        current_price: price,
        current_price_source: CurrentPriceSource::AggTradeLast,
        range_high: Some(price),
        range_low: Some(price - 500.0),
        window_open: price - 100.0,
        window_high: Some(price),
        window_low: Some(price - 300.0),
        orderbook_summary: None,
        above: Vec::new(),
        below: Vec::new(),
        structure_profiles: Vec::new(),
        monitor: Some(monitor.clone()),
    };
    LiquidityApiSnapshotV1 {
        schema_version: "v1".to_owned(),
        generated_at,
        symbol: "BTCUSDT".to_owned(),
        refresh_ms: 100,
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
                max_total_latency_ms: Some(20),
                max_orderbook_age_ms: Some(20),
                is_execution_grade: true,
            },
            market_clock: MarketClockSnapshot {
                latest_exchange_event_time: Some(generated_at),
                latest_transaction_time: Some(generated_at),
                latest_local_received_at: Some(generated_at),
                engine_processed_at: generated_at,
                emitted_at: generated_at,
            },
            recent_agg_trades,
            depth_behavior: None,
            open_interest: trading_system::open_interest::OpenInterestSnapshotV1::default(),
            signal_age_ms: Some(20),
            is_execution_grade: true,
        },
    }
}

async fn health_handler(State(state): State<FakeState>) -> Json<LiquidityServiceHealthV1> {
    state.counts.health.fetch_add(1, Ordering::SeqCst);
    Json(state.health)
}

async fn snapshot_handler(State(state): State<FakeState>) -> Json<LiquidityApiSnapshotV1> {
    state.counts.snapshot.fetch_add(1, Ordering::SeqCst);
    Json(snapshot(
        Utc::now() - chrono::Duration::milliseconds(100),
        100_000.0,
        1,
    ))
}

async fn events_handler(State(state): State<FakeState>) -> impl IntoResponse {
    state.counts.events.fetch_add(1, Ordering::SeqCst);
    let now = Utc::now();
    let fresh = snapshot(now - chrono::Duration::milliseconds(50), 101_000.0, 2);
    let stale = snapshot(now - chrono::Duration::seconds(10), 102_000.0, 3);
    let event_body = [fresh, stale]
        .into_iter()
        .map(|snapshot| LiquidityApiEventV1 {
            schema_version: "v1".to_owned(),
            generated_at: snapshot.generated_at,
            symbol: snapshot.symbol,
            refresh_ms: snapshot.refresh_ms,
            kind: LiquidityEventKind::SnapshotUpdated,
            payload: LiquidityApiEventPayloadV1::SnapshotUpdated {
                snapshot: snapshot.snapshot,
            },
        })
        .map(|event| format!("{}\n", serde_json::to_string(&event).unwrap()))
        .collect::<String>();
    ([("content-type", "application/x-ndjson")], event_body)
}

async fn oi_handler(State(state): State<FakeState>) -> Json<serde_json::Value> {
    state.counts.oi.fetch_add(1, Ordering::SeqCst);
    Json(serde_json::json!({
        "openInterest": "10000.0",
        "time": state.oi_time_ms,
    }))
}

async fn start_fake_server() -> (String, Arc<RequestCounts>, tokio::task::JoinHandle<()>) {
    let actual_now = Utc::now();
    let counts = Arc::new(RequestCounts::default());
    let state = FakeState {
        health: healthy(actual_now),
        oi_time_ms: actual_now.timestamp_millis(),
        counts: Arc::clone(&counts),
    };
    let app = Router::new()
        .route("/v1/liquidity/health", get(health_handler))
        .route("/v1/liquidity/snapshot", get(snapshot_handler))
        .route("/v1/liquidity/events", get(events_handler))
        .route("/fapi/v1/openInterest", get(oi_handler))
        .with_state(state);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let handle = tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    (format!("http://{address}"), counts, handle)
}

fn temp_output_dir() -> PathBuf {
    std::env::temp_dir().join(format!(
        "crowd-entry-process-{}-{}",
        std::process::id(),
        Utc::now().timestamp_nanos_opt().unwrap_or_default()
    ))
}

fn csv_line_count(path: &Path) -> usize {
    fs::read_to_string(path)
        .map(|contents| contents.lines().count())
        .unwrap_or(0)
}

fn child_output(child: &mut Child) -> String {
    let mut output = String::new();
    if let Some(stdout) = child.stdout.as_mut() {
        let _ = stdout.read_to_string(&mut output);
    }
    if let Some(stderr) = child.stderr.as_mut() {
        let _ = stderr.read_to_string(&mut output);
    }
    output
}

#[tokio::test]
async fn foreground_command_isolated_registers_once_and_exits_on_first_sigint() {
    let (base, counts, server) = start_fake_server().await;
    let test_root = temp_output_dir();
    let output_dir = test_root.join("crowd_entry_forecast");
    fs::create_dir_all(&output_dir).unwrap();
    let configured_settlement_database = test_root.join("existing-settlement.sqlite3");
    let config_path = test_root.join("config.yaml");
    let mut config = Config::default();
    config.crowd_entry_forecast.monte_carlo_paths = 1_000;
    config.crowd_entry_forecast.monte_carlo_batches = 10;
    config.settlement.database_path = configured_settlement_database.display().to_string();
    fs::write(&config_path, serde_yaml::to_string(&config).unwrap()).unwrap();
    let mut sentinel = ChildGuard(Command::new("sleep").arg("30").spawn().unwrap());
    let mut forecaster = ChildGuard(
        Command::new(env!("CARGO_BIN_EXE_trading_system"))
            .current_dir(env!("CARGO_MANIFEST_DIR"))
            .args([
                "crowd-entry-forecast",
                "--config",
                config_path.to_str().unwrap(),
                "--liquidity-url",
                &format!("{base}/v1/liquidity/snapshot"),
                "--output-dir",
                output_dir.to_str().unwrap(),
            ])
            .env("BINANCE_FUTURES_REST", &base)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap(),
    );

    let forecasts = output_dir.join("signal_forecasts_v1.csv");
    let probabilities = output_dir.join("signal_monte_carlo_probabilities_v1.csv");
    let path_probabilities = output_dir.join("signal_crowd_path_probabilities_v1.csv");
    let path_settlements = output_dir.join("signal_crowd_path_settlements_v1.csv");
    let mut registered = false;
    for _ in 0..100 {
        if csv_line_count(&forecasts) == 2
            && csv_line_count(&probabilities) == 2
            && csv_line_count(&path_probabilities) == 2
        {
            registered = true;
            break;
        }
        if let Some(status) = forecaster.0.try_wait().unwrap() {
            let output = child_output(&mut forecaster.0);
            panic!("forecaster exited early with {status}: {output}");
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    if !registered {
        let _ = Command::new("kill")
            .args(["-INT", &forecaster.0.id().to_string()])
            .status();
        for _ in 0..40 {
            if forecaster.0.try_wait().unwrap().is_some() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let output = child_output(&mut forecaster.0);
        panic!("all zones in one snapshot should register exactly one contract: {output}");
    }
    assert!(counts.health.load(Ordering::SeqCst) >= 1);
    assert!(counts.snapshot.load(Ordering::SeqCst) >= 1);
    for _ in 0..40 {
        if counts.events.load(Ordering::SeqCst) >= 1 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(counts.events.load(Ordering::SeqCst) >= 1);

    let signal_status = Command::new("kill")
        .args(["-INT", &forecaster.0.id().to_string()])
        .status()
        .unwrap();
    assert!(signal_status.success());
    let mut exit_status = None;
    for _ in 0..40 {
        if let Some(status) = forecaster.0.try_wait().unwrap() {
            exit_status = Some(status);
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let status = exit_status.expect("first SIGINT must stop the command within two seconds");
    let output = child_output(&mut forecaster.0);
    assert!(status.success(), "graceful SIGINT failed: {output}");
    assert!(output.contains("[就绪] Crowd Entry"), "{output}");
    assert!(output.contains("[保活] 十分钟结算概率不可用"), "{output}");
    assert!(output.contains("[保活] 十分钟结算概率 UP"), "{output}");
    assert!(output.contains("结构概率·尚未经验校准"), "{output}");
    assert!(output.contains("阶段=冻结待结算"), "{output}");
    assert!(output.contains("[首次冻结] BTCUSDT"), "{output}");
    assert!(output.contains("无条件概率（从当前状态出发）"), "{output}");
    assert!(
        output.contains("完整路径概率（分母：全部有效模拟路径）"),
        "{output}"
    );
    assert!(
        output.contains("条件路径概率（仅作机制解释，不改变模型方向）"),
        "{output}"
    );
    assert!(output.contains("模型方向"), "{output}");
    assert!(output.contains("方向依据"), "{output}");
    assert!(output.contains("路径解释"), "{output}");
    assert!(!output.contains("人工建议"), "{output}");
    assert!(
        output.contains("★ 蒙特卡洛结算概率（十分钟固定结算）"),
        "{output}"
    );
    assert!(output.contains("输入样本"), "{output}");
    assert!(output.contains("模拟说明"), "{output}");
    assert!(output.contains("固定结算"), "{output}");
    assert!(!output.contains("开仓方向"), "{output}");
    assert_eq!(csv_line_count(&probabilities), 2);
    assert_eq!(csv_line_count(&path_probabilities), 2);
    assert!(
        fs::read_to_string(&probabilities)
            .unwrap()
            .lines()
            .nth(1)
            .is_some_and(|row| row.contains(",READY,"))
    );
    assert!(
        fs::read_to_string(&path_probabilities)
            .unwrap()
            .lines()
            .nth(1)
            .is_some_and(|row| row.contains("crowd_entry_path_mc.v2"))
    );
    assert!(!output.contains("胜率"), "{output}");
    assert!(!output.contains("模型概率"), "{output}");
    assert!(
        !output.to_ascii_lowercase().contains("polymarket"),
        "{output}"
    );
    assert!(output.contains("[退出] Crowd Entry 已停止"), "{output}");
    assert_eq!(
        output.matches("[暂停] 行情事件流中断").count(),
        0,
        "{output}"
    );
    assert_eq!(
        output.matches("[恢复] 行情事件流已恢复").count(),
        0,
        "{output}"
    );
    assert!(!output.contains("[crowd-entry]"), "{output}");
    assert!(!output.contains("[翻转] 区域"), "{output}");
    assert!(!output.contains("direction="), "{output}");
    assert!(!output.contains("state="), "{output}");
    assert!(!output.contains("SIGKILL"));
    assert!(!output.contains("[停止]"));

    assert!(sentinel.0.try_wait().unwrap().is_none());
    let health_response = reqwest::get(format!("{base}/v1/liquidity/health"))
        .await
        .unwrap();
    assert!(health_response.status().is_success());
    assert!(!server.is_finished());

    let allowed = [
        "signal_forecasts_v1.csv",
        "signal_paths_v1.csv",
        "signal_monte_carlo_input_snapshots_v1.csv",
        "joint_market_frames_v1.csv",
        "joint_path_estimates_v1.csv",
        "joint_path_settlements_v1.csv",
        "joint_path_runtime_state_v1.json",
        "signal_monte_carlo_probabilities_v1.csv",
        "signal_crowd_path_probabilities_v1.csv",
        "signal_crowd_path_settlements_v1.csv",
        "signal_monte_carlo_settlements_v1.csv",
        "signal_settlement_control_v1.sqlite3",
        "signal_settlement_control_v1.sqlite3-shm",
        "signal_settlement_control_v1.sqlite3-wal",
        "candidate_events.jsonl",
        "probability_paths.jsonl",
        "formal_signals.jsonl",
        "path_events.jsonl",
        "settlements.jsonl",
        "runtime_state.json",
        "probability_analysis_samples_v1.csv",
        "probability_calibration_v1.json",
        "failure_patterns_v1.json",
    ];
    let output_names = fs::read_dir(&output_dir)
        .unwrap()
        .filter_map(Result::ok)
        .map(|entry| entry.file_name().to_string_lossy().to_string())
        .collect::<Vec<_>>();
    assert!(
        output_names
            .iter()
            .all(|name| allowed.contains(&name.as_str()))
    );
    assert!(output_names.contains(&"signal_forecasts_v1.csv".to_owned()));
    assert!(output_names.contains(&"signal_paths_v1.csv".to_owned()));
    assert!(output_names.contains(&"signal_monte_carlo_input_snapshots_v1.csv".to_owned()));
    assert!(output_names.contains(&"joint_market_frames_v1.csv".to_owned()));
    assert!(output_names.contains(&"joint_path_estimates_v1.csv".to_owned()));
    assert!(output_names.contains(&"joint_path_settlements_v1.csv".to_owned()));
    assert!(output_names.contains(&"signal_monte_carlo_probabilities_v1.csv".to_owned()));
    assert!(output_names.contains(&"signal_crowd_path_probabilities_v1.csv".to_owned()));
    assert!(output_names.contains(&"signal_crowd_path_settlements_v1.csv".to_owned()));
    assert_eq!(csv_line_count(&path_settlements), 1);
    assert!(output_names.contains(&"signal_monte_carlo_settlements_v1.csv".to_owned()));
    assert!(output_names.contains(&"signal_settlement_control_v1.sqlite3".to_owned()));
    assert!(!output_names.contains(&"advice_v2.csv".to_owned()));
    assert!(!output_names.contains(&"settlements_v2.csv".to_owned()));
    assert!(!configured_settlement_database.exists());

    let help = Command::new(env!("CARGO_BIN_EXE_trading_system"))
        .args(["crowd-entry-forecast", "--help"])
        .output()
        .unwrap();
    assert!(help.status.success());
    let help = String::from_utf8(help.stdout).unwrap().to_ascii_lowercase();
    assert!(help.contains("--config"));
    assert!(help.contains("--liquidity-url"));
    assert!(help.contains("--output-dir"));
    assert!(!help.contains("polymarket"));
    assert!(!help.contains("asset-id"));
    assert!(!help.contains("order"));
    assert!(!help.contains("paper"));
    assert!(!help.contains("live"));

    server.abort();
    drop(forecaster);
    drop(sentinel);
    fs::remove_dir_all(test_root).unwrap();
}

#[test]
fn standalone_command_rejects_paper_or_live_configuration_before_connecting() {
    for execution_mode in ["paper", "live"] {
        let test_root = temp_output_dir().join(execution_mode);
        fs::create_dir_all(&test_root).unwrap();
        let config_path = test_root.join("config.yaml");
        let mut config = Config::default();
        config.crowd_entry_forecast.dual_shadow_sampling_enabled = true;
        config.crowd_entry_forecast.allow_paper = execution_mode == "paper";
        config.crowd_entry_forecast.allow_live = execution_mode == "live";
        fs::write(&config_path, serde_yaml::to_string(&config).unwrap()).unwrap();

        let output = Command::new(env!("CARGO_BIN_EXE_trading_system"))
            .current_dir(env!("CARGO_MANIFEST_DIR"))
            .args([
                "crowd-entry-forecast",
                "--config",
                config_path.to_str().unwrap(),
                "--liquidity-url",
                "http://127.0.0.1:1/v1/liquidity/snapshot",
                "--output-dir",
                test_root.join("output").to_str().unwrap(),
            ])
            .output()
            .unwrap();

        assert!(!output.status.success());
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains("research-only"), "{stderr}");
        assert!(!test_root.join("output").exists());
        fs::remove_dir_all(test_root).unwrap();
    }
}

#[test]
fn formal_joint_path_mode_rejects_a_missing_artifact_without_v5_fallback() {
    let test_root = temp_output_dir().join("formal-missing-artifact");
    fs::create_dir_all(&test_root).unwrap();
    let config_path = test_root.join("config.yaml");
    let mut config = Config::default();
    config.crowd_entry_forecast.joint_path_mode = CrowdEntryJointPathMode::Formal;
    config.crowd_entry_forecast.joint_path_artifact_path = test_root
        .join("missing-joint-path-v6.json")
        .display()
        .to_string();
    fs::write(&config_path, serde_yaml::to_string(&config).unwrap()).unwrap();

    let output = Command::new(env!("CARGO_BIN_EXE_trading_system"))
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .args([
            "crowd-entry-forecast",
            "--config",
            config_path.to_str().unwrap(),
            "--liquidity-url",
            "http://127.0.0.1:1/v1/liquidity/snapshot",
            "--output-dir",
            test_root.join("output").to_str().unwrap(),
        ])
        .output()
        .unwrap();

    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("v5 fallback is disabled"), "{stderr}");
    assert!(stderr.contains("missing-joint-path-v6.json"), "{stderr}");
    assert!(!test_root.join("output").exists());
    fs::remove_dir_all(test_root).unwrap();
}
