use std::{
    collections::VecDeque,
    fs,
    path::{Path, PathBuf},
};

use anyhow::Context;

use super::helpers::{Config, RuntimeRecorder, isolated_test_config};
use crate::{
    alpha::ten_minute_pricing::{
        TenMinuteCrossMarketFeaturesV1, TenMinuteOrderBookFeaturesV1, TenMinutePricingContextV1,
    },
    app::{
        poly_two_leg_samples::{
            MARKOUT_HEADER, PendingPolyTwoLegSample,
            PolyTwoLegSampleCollector as LivePolyTwoLegSampleCollector, fixed_payoff_outcome,
            log_return_bps, markout_fields, settlement_id,
        },
        poly_two_leg_settlement::{PolyTwoLegSettlementAdapter, resolve_poly_two_leg_payload},
        polymarket_context::two_leg::{
            AsOfDirectionalQuote, DirectionalContractIdentity, LegStatus, PolyTwoLegPairV1,
        },
    },
    features::poly_two_leg_time::{SamplePhase, TwoLegTimeProtocol},
    settlement::{
        SettlementAdapter, SettlementCompatibilityContract, SettlementEvidence, SettlementId,
        StoredSettlementResult,
    },
    types::TenMinuteBaseFeaturesV1,
};
use trading_infra::storage::csv::parse_line;
use trading_infra::storage::managed_csv::{CsvHeaderPolicy, prepare_csv_header};

#[derive(Debug, Clone, PartialEq)]
struct PolyTwoLegSettlement {
    outcome: String,
    up_result_r: Option<f64>,
    compatibility: SettlementCompatibilityContract,
}

struct PolyTwoLegSampleCollector {
    live: LivePolyTwoLegSampleCollector,
    pending: VecDeque<PendingPolyTwoLegSample>,
    pending_file: PathBuf,
    markouts_file: PathBuf,
    mode: crate::config::SettlementLaneMode,
    max_markout_lag_ms: i64,
}

impl PolyTwoLegSampleCollector {
    fn new(config: &Config) -> Self {
        let pending_file = PathBuf::from(&config.poly_two_leg_research.pending_path);
        let markouts_file = PathBuf::from(&config.poly_two_leg_research.markouts_path);
        let mode = config
            .settlement
            .mode(crate::config::SettlementLane::PolyTwoLeg);
        let mut pending = if mode == crate::config::SettlementLaneMode::Kernel {
            VecDeque::new()
        } else {
            load_historical_pending(&pending_file).unwrap()
        };
        if mode != crate::config::SettlementLaneMode::Kernel {
            let settled = crate::app::settlement_reconciliation::load_csv_ids(
                &markouts_file,
                "settlement_id",
            )
            .unwrap();
            pending.retain(|sample| !settled.contains(&settlement_id(sample)));
            persist_historical_pending(&pending_file, &pending).unwrap();
        }
        prepare_csv_header(
            &markouts_file,
            MARKOUT_HEADER,
            CsvHeaderPolicy::RotateTimestampedLegacyExtensionOnMismatch,
        )
        .unwrap();
        Self {
            live: LivePolyTwoLegSampleCollector::new(config),
            pending,
            pending_file,
            markouts_file,
            mode,
            max_markout_lag_ms: config.poly_two_leg_research.max_markout_lag_ms,
        }
    }

    fn should_sample(&self, window_start_ms: i64, as_of_ms: i64) -> bool {
        self.live.should_sample(window_start_ms, as_of_ms)
    }

    #[allow(clippy::too_many_arguments)]
    fn observe_pair(
        &mut self,
        phase: SamplePhase,
        sample_time_ms: i64,
        strike_price: f64,
        current_price: f64,
        pair: PolyTwoLegPairV1,
        recorder: &RuntimeRecorder,
    ) -> anyhow::Result<Option<String>> {
        self.observe_pair_with_context(
            phase,
            sample_time_ms,
            strike_price,
            current_price,
            pair,
            None,
            recorder,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn observe_pair_with_context(
        &mut self,
        phase: SamplePhase,
        sample_time_ms: i64,
        strike_price: f64,
        current_price: f64,
        pair: PolyTwoLegPairV1,
        pricing_context: Option<&TenMinutePricingContextV1>,
        recorder: &RuntimeRecorder,
    ) -> anyhow::Result<Option<String>> {
        let database = self.pending_file.with_file_name("test-settlement.sqlite3");
        let store = crate::settlement::SqliteSettlementStore::open(database, 5_000)?;
        let mut kernel = crate::settlement::SettlementKernel::new(store);
        self.observe_pair_with_kernel(
            phase,
            sample_time_ms,
            strike_price,
            current_price,
            pair,
            pricing_context,
            recorder,
            &mut kernel,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn observe_pair_with_kernel(
        &mut self,
        phase: SamplePhase,
        sample_time_ms: i64,
        strike_price: f64,
        current_price: f64,
        pair: PolyTwoLegPairV1,
        pricing_context: Option<&TenMinutePricingContextV1>,
        recorder: &RuntimeRecorder,
        kernel: &mut crate::settlement::SettlementKernel,
    ) -> anyhow::Result<Option<String>> {
        let mut legacy_kernel = if self.mode == crate::config::SettlementLaneMode::Legacy {
            Some(crate::settlement::SettlementKernel::new(
                crate::settlement::SqliteSettlementStore::open(
                    self.pending_file.with_file_name("legacy-fixture.sqlite3"),
                    5_000,
                )?,
            ))
        } else {
            None
        };
        let registration_kernel = legacy_kernel.as_mut().unwrap_or(kernel);
        let sample = self.live.observe_pair_with_kernel(
            phase,
            sample_time_ms,
            strike_price,
            current_price,
            pair,
            pricing_context,
            recorder,
            registration_kernel,
        )?;
        let Some(sample_id) = sample else {
            return Ok(None);
        };
        if self.mode != crate::config::SettlementLaneMode::Kernel {
            let task = registration_kernel
                .store()
                .nonterminal_tasks()?
                .into_iter()
                .find(|task| task.payload_json["sample_id"] == sample_id)
                .context("historical Poly two-leg fixture task")?;
            self.pending
                .push_back(serde_json::from_value(task.payload_json)?);
            persist_historical_pending(&self.pending_file, &self.pending)?;
        }
        Ok(Some(sample_id))
    }

    fn observe_agg_trades(
        &mut self,
        trades: &[crate::liquidity::service::contracts::AggTradeSnapshot],
        recorder: &RuntimeRecorder,
    ) -> anyhow::Result<Vec<PolyTwoLegSettlement>> {
        let mut ordered = trades
            .iter()
            .filter(|trade| trade.price.is_finite() && trade.price > 0.0)
            .collect::<Vec<_>>();
        ordered.sort_by_key(|trade| (trade.ts, trade.aggregate_trade_id));
        let mut settlements = Vec::new();
        for trade in ordered {
            settlements.extend(self.observe_price(
                trade.ts.timestamp_millis(),
                trade.price,
                recorder,
            )?);
        }
        Ok(settlements)
    }

    fn observe_price(
        &mut self,
        now_ms: i64,
        price: f64,
        recorder: &RuntimeRecorder,
    ) -> anyhow::Result<Vec<PolyTwoLegSettlement>> {
        if self.mode == crate::config::SettlementLaneMode::Kernel
            || !price.is_finite()
            || price <= 0.0
        {
            return Ok(Vec::new());
        }
        for pending in &mut self.pending {
            pending.best_price = pending.best_price.max(price);
            pending.worst_price = pending.worst_price.min(price);
        }
        let mut retained = VecDeque::new();
        let mut settlements = Vec::new();
        while let Some(pending) = self.pending.pop_front() {
            if now_ms < pending.target_settlement_ms {
                retained.push_back(pending);
                continue;
            }
            let lag_ms = now_ms.saturating_sub(pending.target_settlement_ms);
            let timely = lag_ms <= self.max_markout_lag_ms;
            let (outcome, up_result_r, up_win) =
                fixed_payoff_outcome(timely, pending.strike_price, price);
            let fields = markout_fields(
                &pending,
                now_ms,
                lag_ms,
                timely,
                price,
                up_win,
                outcome,
                up_result_r,
            )?;
            recorder.record_csv_row_confirmed(
                &self.markouts_file,
                MARKOUT_HEADER,
                fields,
                CsvHeaderPolicy::RotateTimestampedLegacyExtensionOnMismatch,
            )?;
            settlements.push(PolyTwoLegSettlement {
                outcome: outcome.into(),
                up_result_r,
                compatibility: SettlementCompatibilityContract {
                    settlement_id: SettlementId::new(
                        crate::config::SettlementLane::PolyTwoLeg,
                        settlement_id(&pending),
                    )?,
                    price,
                    outcome: outcome.into(),
                    lag_ms,
                    mfe_bps: Some(log_return_bps(pending.entry_price, pending.best_price)),
                    mae_bps: Some(log_return_bps(pending.entry_price, pending.worst_price)),
                },
            });
        }
        self.pending = retained;
        persist_historical_pending(&self.pending_file, &self.pending)?;
        Ok(settlements)
    }

    fn pending_len(&self) -> usize {
        self.pending.len()
    }

    fn pending_payloads_for_test(&self) -> Vec<PendingPolyTwoLegSample> {
        self.pending.iter().cloned().collect()
    }

    fn persistence_failed(&self) -> bool {
        self.live.persistence_failed()
    }
}

fn load_historical_pending(path: &Path) -> anyhow::Result<VecDeque<PendingPolyTwoLegSample>> {
    match fs::read(path) {
        Ok(contents) if contents.is_empty() => Ok(VecDeque::new()),
        Ok(contents) => serde_json::from_slice(&contents)
            .with_context(|| format!("failed to decode {}", path.display())),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(VecDeque::new()),
        Err(error) => Err(error).with_context(|| format!("failed to read {}", path.display())),
    }
}

fn persist_historical_pending(
    path: &Path,
    pending: &VecDeque<PendingPolyTwoLegSample>,
) -> anyhow::Result<()> {
    trading_infra::storage::atomic_json::write_compact(path, pending)
        .with_context(|| format!("failed to persist {}", path.display()))
}

fn agg_trade(ts_ms: i64, price: f64) -> crate::liquidity::service::contracts::AggTradeSnapshot {
    let ts = chrono::DateTime::from_timestamp_millis(ts_ms).expect("valid timestamp");
    crate::liquidity::service::contracts::AggTradeSnapshot {
        aggregate_trade_id: Some(ts_ms as u64),
        ts,
        price,
        quantity: 1.0,
        aggressive_buy: true,
        exchange_event_time: Some(ts),
        transaction_time: Some(ts),
        local_received_at: ts,
    }
}

fn config(label: &str) -> Config {
    let mut config = isolated_test_config(label);
    config.settlement.lanes.poly_two_leg = crate::config::SettlementLaneMode::Legacy;
    let root = std::env::temp_dir().join(format!(
        "poly-two-leg-samples-{}-{}",
        std::process::id(),
        label
    ));
    config.poly_two_leg_research.samples_path =
        root.join("samples.csv").to_string_lossy().into_owned();
    config.poly_two_leg_research.markouts_path =
        root.join("markouts.csv").to_string_lossy().into_owned();
    config.poly_two_leg_research.pending_path =
        root.join("pending.json").to_string_lossy().into_owned();
    config.slo.artifacts_dir = root.join("slo").to_string_lossy().into_owned();
    config.poly_two_leg_research.max_markout_lag_ms = 5_000;
    config
}

fn identity(market: &str, start_ms: i64, end_ms: i64) -> DirectionalContractIdentity {
    DirectionalContractIdentity {
        market_key: market.into(),
        up_asset_id: format!("{market}-up"),
        down_asset_id: format!("{market}-down"),
        contract_start_ms: start_ms,
        contract_end_ms: end_ms,
    }
}

fn quote(identity: &DirectionalContractIdentity, event_ms: i64) -> AsOfDirectionalQuote {
    AsOfDirectionalQuote {
        market_key: identity.market_key.clone(),
        up_asset_id: identity.up_asset_id.clone(),
        down_asset_id: identity.down_asset_id.clone(),
        contract_start_ms: identity.contract_start_ms,
        contract_end_ms: identity.contract_end_ms,
        quote_event_ms: event_ms,
        received_ms: event_ms + 5,
        quote_age_ms: 0,
        up_probability: 0.60,
        down_probability: 0.40,
        spread: 0.02,
    }
}

fn pair(phase: SamplePhase, sample_ms: i64) -> PolyTwoLegPairV1 {
    let first = identity("c1", 0, 300_000);
    let second = identity("c2", 300_000, 600_000);
    let first_is_live = matches!(phase, SamplePhase::M0 | SamplePhase::M3);
    PolyTwoLegPairV1 {
        schema_version: "poly-two-leg-pair.v1".into(),
        protocol: TwoLegTimeProtocol::for_window_start(0),
        first_leg_contract: Some(first.clone()),
        second_leg_contract: Some(second.clone()),
        first_leg_quote: first_is_live.then(|| quote(&first, sample_ms)),
        second_leg_quote: (!first_is_live).then(|| quote(&second, sample_ms)),
        first_leg_status: if first_is_live {
            LegStatus::Live
        } else {
            LegStatus::Settled
        },
        second_leg_status: if first_is_live {
            LegStatus::NotStarted
        } else {
            LegStatus::Live
        },
        blockers: Vec::new(),
    }
}

fn line_count(path: &str) -> usize {
    fs::read_to_string(path)
        .expect("research csv")
        .lines()
        .count()
}

fn pricing_context(generated_at_ms: i64) -> TenMinutePricingContextV1 {
    let mut base = TenMinuteBaseFeaturesV1::default();
    base.ready = true;
    base.blockers.clear();
    base.remaining_secs = 550;
    base.distance_to_strike_bps = Some(5.0);
    base.remaining_volatility_bps = Some(20.0);
    base.z_to_strike = Some(0.25);
    let mut order_book = TenMinuteOrderBookFeaturesV1::default();
    order_book.ready = true;
    order_book.blockers.clear();
    order_book.execution_grade = true;
    TenMinutePricingContextV1 {
        schema_version: "ten_minute_pricing_context.v1".into(),
        generated_at_ms,
        base,
        order_book,
        cross_market: TenMinuteCrossMarketFeaturesV1::default(),
    }
}

#[test]
fn poly_two_leg_samples_are_idempotent_and_pending_survives_restart() {
    let config = config("restart");
    let recorder = RuntimeRecorder::new(&config);
    let old_v2_path = PathBuf::from(&config.ten_minute_pricing.samples_path);
    fs::create_dir_all(old_v2_path.parent().expect("v2 parent")).expect("v2 parent");
    fs::write(&old_v2_path, "existing-v2\n").expect("old v2 sentinel");
    let mut collector = PolyTwoLegSampleCollector::new(&config);

    let first = collector
        .observe_pair(
            SamplePhase::M0,
            0,
            100.0,
            100.0,
            pair(SamplePhase::M0, 0),
            &recorder,
        )
        .expect("record M0");
    let duplicate = collector
        .observe_pair(
            SamplePhase::M0,
            0,
            100.0,
            100.0,
            pair(SamplePhase::M0, 0),
            &recorder,
        )
        .expect("dedupe M0");

    assert!(first.is_some());
    assert!(duplicate.is_none());
    assert_eq!(line_count(&config.poly_two_leg_research.samples_path), 2);
    let new_samples = fs::read_to_string(&config.poly_two_leg_research.samples_path).unwrap();
    let header = new_samples.lines().next().unwrap();
    assert!(header.contains("poly_path_up_probability"));
    assert!(header.contains("binance_fair_up_probability"));
    assert!(header.contains("fused_up_probability"));
    assert!(header.contains("z_to_strike"));
    assert!(header.contains("pricing_context_json"));
    assert_eq!(fs::read_to_string(&old_v2_path).unwrap(), "existing-v2\n");
    drop(collector);

    let mut restored = PolyTwoLegSampleCollector::new(&config);
    let after_restart = restored
        .observe_pair(
            SamplePhase::M0,
            0,
            100.0,
            100.0,
            pair(SamplePhase::M0, 0),
            &recorder,
        )
        .expect("restart dedupe");
    assert!(after_restart.is_none());
    assert_eq!(restored.pending_len(), 1);
    assert_eq!(line_count(&config.poly_two_leg_research.samples_path), 2);
}

#[test]
fn poly_two_leg_rejects_strike_change_within_same_event() {
    let config = config("immutable-strike");
    let recorder = RuntimeRecorder::new(&config);
    let mut collector = PolyTwoLegSampleCollector::new(&config);
    collector
        .observe_pair(
            SamplePhase::M0,
            5_000,
            100.0,
            100.0,
            pair(SamplePhase::M0, 5_000),
            &recorder,
        )
        .expect("record M0")
        .expect("M0 sample id");

    let changed = collector
        .observe_pair(
            SamplePhase::M3,
            185_000,
            101.0,
            100.5,
            pair(SamplePhase::M3, 185_000),
            &recorder,
        )
        .expect("reject changed strike without failing recorder");

    assert_eq!(changed, None);
    assert_eq!(collector.pending_len(), 1);
    assert_eq!(line_count(&config.poly_two_leg_research.samples_path), 2);
}

#[test]
fn poly_two_leg_waits_for_fresh_phase_quote_before_final_diagnostic() {
    let config = config("phase-delay");
    let recorder = RuntimeRecorder::new(&config);
    let mut collector = PolyTwoLegSampleCollector::new(&config);

    assert!(!collector.should_sample(0, 4_999));
    assert!(collector.should_sample(0, 5_000));

    let mut missing = pair(SamplePhase::M0, 5_000);
    missing.first_leg_quote = None;
    missing.first_leg_status = LegStatus::Missing;
    missing.blockers = vec!["first_leg_quote_missing".into()];
    let waiting = collector
        .observe_pair(
            SamplePhase::M0,
            5_000,
            100.0,
            100.0,
            missing.clone(),
            &recorder,
        )
        .expect("wait for fresh quote");
    assert!(waiting.is_none());
    assert_eq!(collector.pending_len(), 0);

    let diagnostic = collector
        .observe_pair(SamplePhase::M0, 50_000, 100.0, 100.0, missing, &recorder)
        .expect("record final missing diagnostic");
    assert!(diagnostic.is_some());
    assert_eq!(collector.pending_len(), 1);
}

#[test]
fn missing_poly_quote_does_not_suppress_binance_probability_channel() {
    let config = config("independent-binance-channel");
    let recorder = RuntimeRecorder::new(&config);
    let mut collector = PolyTwoLegSampleCollector::new(&config);
    let mut missing = pair(SamplePhase::M0, 50_000);
    missing.first_leg_quote = None;
    missing.first_leg_status = LegStatus::Missing;

    collector
        .observe_pair_with_context(
            SamplePhase::M0,
            50_000,
            100.0,
            100.0,
            missing,
            Some(&pricing_context(50_000)),
            &recorder,
        )
        .expect("record diagnostic with independent Binance channel");

    let csv = fs::read_to_string(&config.poly_two_leg_research.samples_path).unwrap();
    let mut lines = csv.lines();
    let header = parse_line(lines.next().unwrap());
    let row = parse_line(lines.next().unwrap());
    let index = |name: &str| header.iter().position(|value| value == name).unwrap();
    assert!(!row[index("binance_raw_up_probability")].is_empty());
    assert_eq!(row[index("binance_ready")], "false");
    assert_eq!(row[index("fused_ready")], "false");
    assert!(row[index("channel_blockers")].contains("active_poly_quote_missing"));
}

#[test]
fn poly_two_leg_m5_records_intermediate_and_settles_against_original_strike() {
    let config = config("m5-settlement");
    let recorder = RuntimeRecorder::new(&config);
    let mut collector = PolyTwoLegSampleCollector::new(&config);
    collector
        .observe_pair(
            SamplePhase::M5,
            300_000,
            100.0,
            101.0,
            pair(SamplePhase::M5, 300_000),
            &recorder,
        )
        .expect("record M5");

    let samples = fs::read_to_string(&config.poly_two_leg_research.samples_path).unwrap();
    assert!(samples.contains(",100.00000000,101.00000000,101.00000000,"));

    let settlements = collector
        .observe_price(600_000, 100.5, &recorder)
        .expect("settle");
    assert_eq!(settlements.len(), 1);
    assert_eq!(settlements[0].outcome, "WIN");
    assert_eq!(settlements[0].up_result_r, Some(0.8));
    let markouts = fs::read_to_string(&config.poly_two_leg_research.markouts_path).unwrap();
    assert!(markouts.contains(",100.00000000,100.50000000,true,WIN,0.800000,"));
}

#[test]
fn poly_two_leg_uses_first_post_boundary_agg_trade_and_records_protocol() {
    let config = config("agg-trade-settlement");
    let recorder = RuntimeRecorder::new(&config);
    let mut collector = PolyTwoLegSampleCollector::new(&config);
    collector
        .observe_pair(
            SamplePhase::M5,
            300_000,
            100.0,
            101.0,
            pair(SamplePhase::M5, 300_000),
            &recorder,
        )
        .expect("record M5");

    let settlements = collector
        .observe_agg_trades(
            &[
                agg_trade(599_999, 99.0),
                agg_trade(600_001, 101.0),
                agg_trade(600_002, 98.0),
            ],
            &recorder,
        )
        .expect("settle from aggTrade");

    assert_eq!(settlements.len(), 1);
    assert_eq!(settlements[0].outcome, "WIN");
    let markouts = fs::read_to_string(&config.poly_two_leg_research.markouts_path).unwrap();
    let header = markouts.lines().next().unwrap();
    assert!(header.contains("settlement_price_source"));
    assert!(header.contains("settlement_price_protocol"));
    assert!(markouts.contains("AggTradeLast"));
    assert!(markouts.contains(crate::event_contract::SETTLEMENT_PRICE_PROTOCOL));
}

#[test]
fn poly_two_leg_reconciles_stale_pending_after_markout_was_written() {
    let config = config("restore-reconcile");
    let recorder = RuntimeRecorder::new(&config);
    let pending_path = PathBuf::from(&config.poly_two_leg_research.pending_path);
    let mut collector = PolyTwoLegSampleCollector::new(&config);
    collector
        .observe_pair(
            SamplePhase::M5,
            300_000,
            100.0,
            101.0,
            pair(SamplePhase::M5, 300_000),
            &recorder,
        )
        .expect("record M5");
    let stale_pending = fs::read(&pending_path).expect("pending before settlement");

    collector
        .observe_price(600_000, 101.0, &recorder)
        .expect("write markout");
    fs::write(&pending_path, stale_pending).expect("simulate crash before pending checkpoint");

    let restored = PolyTwoLegSampleCollector::new(&config);
    assert_eq!(restored.pending_len(), 0);
}

#[test]
fn poly_two_leg_late_settlement_is_invalid_not_a_loss() {
    let config = config("late");
    let recorder = RuntimeRecorder::new(&config);
    let mut collector = PolyTwoLegSampleCollector::new(&config);
    collector
        .observe_pair(
            SamplePhase::M3,
            180_000,
            100.0,
            99.0,
            pair(SamplePhase::M3, 180_000),
            &recorder,
        )
        .expect("record M3");

    let settlements = collector
        .observe_price(605_001, 101.0, &recorder)
        .expect("late settlement");
    assert_eq!(settlements[0].outcome, "INVALID_LATE");
    assert_eq!(settlements[0].up_result_r, None);
}

#[test]
fn poly_two_leg_write_failure_enters_slo_state() {
    let mut config = config("write-failure");
    let invalid_path = PathBuf::from(&config.poly_two_leg_research.samples_path);
    fs::create_dir_all(&invalid_path).expect("directory at csv path");
    config.poly_two_leg_research.samples_path = invalid_path.to_string_lossy().into_owned();
    let recorder = RuntimeRecorder::new(&config);
    let mut collector = PolyTwoLegSampleCollector::new(&config);

    let result = collector.observe_pair(
        SamplePhase::M0,
        0,
        100.0,
        100.0,
        pair(SamplePhase::M0, 0),
        &recorder,
    );

    assert!(result.is_err());
    assert!(collector.persistence_failed());
    assert!(
        PathBuf::from(&config.slo.artifacts_dir)
            .join("poly_two_leg_recorder.jsonl")
            .exists()
    );
}

fn adapter_evidence(
    external_id: &str,
    actual_ts_ms: i64,
    price: f64,
    timely: bool,
    high_price: f64,
    low_price: f64,
) -> SettlementEvidence {
    SettlementEvidence {
        settlement_id: SettlementId::new(crate::config::SettlementLane::PolyTwoLeg, external_id)
            .unwrap(),
        aggregate_trade_id: 7,
        source: "AggTradeLast".into(),
        target_ts_ms: 600_000,
        actual_ts_ms,
        price,
        lag_ms: actual_ts_ms - 600_000,
        timely,
        aggressive_buy: None,
        high_price: Some(high_price),
        high_ts_ms: Some(actual_ts_ms),
        low_price: Some(low_price),
        low_ts_ms: Some(actual_ts_ms),
    }
}

#[test]
fn poly_two_leg_adapter_matches_legacy_rows_and_extrema() {
    for (label, actual_ts_ms, price, high, low) in [
        ("adapter-win", 600_001, 101.0, 105.0, 95.0),
        ("adapter-loss", 600_001, 99.0, 102.0, 98.0),
        ("adapter-flat", 600_001, 100.0, 101.0, 99.0),
        ("adapter-late", 606_000, 101.0, 101.0, 99.0),
    ] {
        let config = config(label);
        let recorder = RuntimeRecorder::new(&config);
        let mut collector = PolyTwoLegSampleCollector::new(&config);
        collector
            .observe_pair(
                SamplePhase::M5,
                300_000,
                100.0,
                101.0,
                pair(SamplePhase::M5, 300_000),
                &recorder,
            )
            .unwrap();
        let payload = collector.pending_payloads_for_test()[0].clone();
        collector.observe_price(400_000, high, &recorder).unwrap();
        collector.observe_price(500_000, low, &recorder).unwrap();
        collector
            .observe_price(actual_ts_ms, price, &recorder)
            .unwrap();
        let csv = fs::read_to_string(&config.poly_two_leg_research.markouts_path).unwrap();
        let mut lines = csv.lines();
        let header = parse_line(lines.next().unwrap());
        let legacy_fields = parse_line(lines.next().unwrap());
        let evidence = adapter_evidence(
            &crate::app::poly_two_leg_samples::settlement_id(&payload),
            actual_ts_ms,
            price,
            actual_ts_ms - 600_000 <= 5_000,
            high,
            low,
        );

        let adapter = resolve_poly_two_leg_payload(&payload, &evidence).unwrap();

        assert_eq!(adapter.fields, legacy_fields, "{label}");
        assert_eq!(adapter.fields.len(), header.len(), "{label}");
    }
}

#[test]
fn poly_two_leg_duplicate_delivery_after_restart_is_idempotent() {
    let mut config = config("adapter-dedupe");
    // Build a historical pending payload through the retained compatibility collector;
    // the delivery adapter itself is kernel-only.
    config.settlement.lanes.poly_two_leg = crate::config::SettlementLaneMode::Legacy;
    let recorder = RuntimeRecorder::new(&config);
    let mut collector = PolyTwoLegSampleCollector::new(&config);
    collector
        .observe_pair(
            SamplePhase::M5,
            300_000,
            100.0,
            101.0,
            pair(SamplePhase::M5, 300_000),
            &recorder,
        )
        .unwrap();
    let payload = collector.pending_payloads_for_test()[0].clone();
    let evidence = adapter_evidence(
        &crate::app::poly_two_leg_samples::settlement_id(&payload),
        600_001,
        101.0,
        true,
        101.0,
        101.0,
    );
    let result = resolve_poly_two_leg_payload(&payload, &evidence).unwrap();
    let stored = StoredSettlementResult {
        settlement_id: evidence.settlement_id,
        result_version: "poly_two_leg_result.v1".into(),
        result_json: serde_json::to_value(result).unwrap(),
        created_at_ms: 600_001,
        acknowledged_at_ms: None,
    };

    let mut first = PolyTwoLegSettlementAdapter::new(&config);
    let first_receipt = first.deliver(&stored).unwrap();
    drop(first);
    let mut restarted = PolyTwoLegSettlementAdapter::new(&config);
    let second_receipt = restarted.deliver(&stored).unwrap();

    assert!(!first_receipt.already_present);
    assert!(second_receipt.already_present);
    assert_eq!(
        fs::read_to_string(&config.poly_two_leg_research.markouts_path)
            .unwrap()
            .lines()
            .count(),
        2
    );
}

#[test]
fn poly_two_leg_lane_modes_control_pending_and_kernel_registration() {
    for (label, mode, expected_pending, expected_kernel_tasks) in [
        (
            "mode-legacy",
            crate::config::SettlementLaneMode::Legacy,
            1,
            0,
        ),
        (
            "mode-shadow",
            crate::config::SettlementLaneMode::Shadow,
            1,
            1,
        ),
        (
            "mode-kernel",
            crate::config::SettlementLaneMode::Kernel,
            0,
            1,
        ),
    ] {
        let mut config = config(label);
        config.settlement.lanes.poly_two_leg = mode;
        let store =
            crate::settlement::SqliteSettlementStore::open(&config.settlement.database_path, 5_000)
                .unwrap();
        let mut kernel = crate::settlement::SettlementKernel::new(store);
        let recorder = RuntimeRecorder::new(&config);
        let mut collector = PolyTwoLegSampleCollector::new(&config);

        collector
            .observe_pair_with_kernel(
                SamplePhase::M5,
                300_000,
                100.0,
                101.0,
                pair(SamplePhase::M5, 300_000),
                None,
                &recorder,
                &mut kernel,
            )
            .unwrap()
            .expect("sample");

        assert_eq!(collector.pending_len(), expected_pending, "{label}");
        assert_eq!(
            kernel.store().nonterminal_tasks().unwrap().len(),
            expected_kernel_tasks,
            "{label}"
        );
    }
}
