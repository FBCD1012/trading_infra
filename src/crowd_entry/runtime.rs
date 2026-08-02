use std::{collections::HashMap, path::PathBuf, time::Duration};

use anyhow::{Context, ensure};
use chrono::Utc;
use tokio::sync::mpsc;

use crate::{
    config::Config,
    crowd_entry::{
        advice::estimate_structural_advice,
        advice_recorder::AdviceRecorder,
        client::CrowdEntryLiquidityClient,
        display::{
            CrowdEntryDisplayData, format_conflict_block, format_exit_line, format_paused_line,
            format_ready_line, format_registered_block, format_resumed_line, format_reversal_block,
        },
        features::{
            DepthObservationsV1, FeatureObservationsV1, FlowObservationsV1,
            OpenInterestObservation, ZoneFeaturesV1, extract_zone_features,
        },
        forecast::{
            ForecastBook, ForecastBookUpdate, ForecastDirection, ForecastDraft, ForecastId, ZoneId,
            window_start_ms, window_target_ms,
        },
        intensity::{IntentAssessment, IntentDisposition, score_intent},
        recorder::{
            CrowdEntryOutputLayout, FORECAST_SCHEMA_VERSION, ForecastCsvRow, ForecastRecorder,
        },
        settlement::CrowdEntrySettlementRuntime,
        zones::plan_zones,
    },
    exchange::binance_rest::BinanceRestClient,
    liquidity::{
        domain::types::DataConfidence,
        service::{LiquidityApiEventPayloadV1, LiquidityApiEventV1, LiquidityApiSnapshotV1},
    },
    settlement::SettlementTrade,
    types::OiPoint,
};

enum RuntimeMessage {
    Event(LiquidityApiEventV1),
    OpenInterest(OiPoint),
}

struct RuntimeState {
    config: Config,
    recorder: ForecastRecorder,
    advice_recorder: AdviceRecorder,
    settlement: CrowdEntrySettlementRuntime,
    forecasts: ForecastBook,
    execution_grade: Option<bool>,
    zone_display_states: HashMap<ZoneId, ZoneDisplayState>,
    previous_oi: Option<OpenInterestObservation>,
    latest_oi: Option<OpenInterestObservation>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ExecutionGradeTransition {
    Unchanged,
    Paused,
    Resumed,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct ZoneDisplayState {
    conflict_reported: bool,
    frozen: Option<ForecastDirection>,
    reversal_reported: bool,
}

pub async fn run(config: Config, liquidity_url: String, output_dir: PathBuf) -> anyhow::Result<()> {
    ensure!(
        !config.crowd_entry_forecast.allow_paper && !config.crowd_entry_forecast.allow_live,
        "crowd-entry forecast is research-only; Paper/Live flags must remain false"
    );
    let layout = CrowdEntryOutputLayout::resolve(&output_dir, &config)?;
    let client = CrowdEntryLiquidityClient::new(&liquidity_url)?;
    let health = tokio::select! {
        result = client.wait_until_healthy(Duration::from_millis(500)) => result?,
        signal = tokio::signal::ctrl_c() => {
            signal.context("failed to listen for Ctrl-C")?;
            println!("{}", format_exit_line());
            return Ok(());
        }
    };
    let recorder = ForecastRecorder::open(&layout.forecasts_csv)?;
    let advice_recorder = AdviceRecorder::open(&layout.advice_csv)?;
    let settlement = CrowdEntrySettlementRuntime::open(
        &layout.settlement_database,
        &layout.settlements_csv,
        &layout.advice_settlements_csv,
        &config,
    )?;
    let bootstrap = client.fetch_snapshot().await?;
    ensure!(
        bootstrap.symbol == config.futures_pair,
        "liquidity symbol {} does not match configured {}",
        bootstrap.symbol,
        config.futures_pair
    );

    println!("{}", format_ready_line(&health.symbol, &layout.output_dir));
    let mut state = RuntimeState {
        config: config.clone(),
        recorder,
        advice_recorder,
        settlement,
        forecasts: ForecastBook::default(),
        execution_grade: None,
        zone_display_states: HashMap::new(),
        previous_oi: None,
        latest_oi: None,
    };
    state.process_snapshot(bootstrap, Utc::now().timestamp_millis())?;

    let (sender, mut receiver) = mpsc::unbounded_channel();
    let event_task = spawn_event_forwarder(client, sender.clone());
    let oi_task = spawn_oi_poller(config, sender);

    loop {
        tokio::select! {
            signal = tokio::signal::ctrl_c() => {
                signal.context("failed to listen for Ctrl-C")?;
                event_task.abort();
                oi_task.abort();
                println!("{}", format_exit_line());
                return Ok(());
            }
            message = receiver.recv() => {
                let Some(message) = message else {
                    event_task.abort();
                    oi_task.abort();
                    anyhow::bail!("crowd-entry input tasks stopped unexpectedly");
                };
                match message {
                    RuntimeMessage::Event(event) => {
                        state.process_event(event, Utc::now().timestamp_millis())?;
                    }
                    RuntimeMessage::OpenInterest(point) => state.update_open_interest(point),
                }
            }
        }
    }
}

fn spawn_event_forwarder(
    client: CrowdEntryLiquidityClient,
    sender: mpsc::UnboundedSender<RuntimeMessage>,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut unavailable = false;
        loop {
            let stream_sender = sender.clone();
            let _stream_exit = client
                .consume_events(|event| {
                    if unavailable {
                        println!("[恢复] 行情事件流已恢复");
                        unavailable = false;
                    }
                    stream_sender
                        .send(RuntimeMessage::Event(event))
                        .map_err(|_| anyhow::anyhow!("crowd-entry runtime receiver closed"))
                })
                .await;
            if sender.is_closed() {
                return;
            }
            if !unavailable {
                eprintln!("[暂停] 行情事件流中断 · 正在重连");
                unavailable = true;
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
    })
}

fn spawn_oi_poller(
    config: Config,
    sender: mpsc::UnboundedSender<RuntimeMessage>,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let rest = BinanceRestClient::new();
        let mut degraded = false;
        let mut interval = tokio::time::interval(Duration::from_secs(
            config.crowd_entry_forecast.oi_poll_interval_secs.max(1),
        ));
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            interval.tick().await;
            let fetch = rest.fetch_open_interest_once(&config.futures_pair);
            match tokio::time::timeout(Duration::from_secs(3), fetch).await {
                Ok(Ok(point)) => {
                    if degraded {
                        println!("[恢复] 持仓量数据已恢复");
                        degraded = false;
                    }
                    if sender.send(RuntimeMessage::OpenInterest(point)).is_err() {
                        return;
                    }
                }
                Ok(Err(_)) | Err(_) => {
                    if !degraded {
                        eprintln!("[降级] 持仓量数据不可用 · 本轮忽略 OI");
                        degraded = true;
                    }
                }
            }
        }
    })
}

impl RuntimeState {
    fn process_event(
        &mut self,
        event: LiquidityApiEventV1,
        observed_at_ms: i64,
    ) -> anyhow::Result<()> {
        if let LiquidityApiEventPayloadV1::SnapshotUpdated { snapshot } = event.payload {
            self.process_snapshot(
                LiquidityApiSnapshotV1 {
                    schema_version: event.schema_version,
                    generated_at: event.generated_at,
                    symbol: event.symbol,
                    refresh_ms: event.refresh_ms,
                    snapshot,
                },
                observed_at_ms,
            )?;
        }
        Ok(())
    }

    fn update_open_interest(&mut self, point: OiPoint) {
        if self
            .latest_oi
            .is_some_and(|latest| point.ts <= latest.observed_at_ms)
        {
            return;
        }
        self.previous_oi = self.latest_oi;
        self.latest_oi = Some(OpenInterestObservation {
            value: point.open_interest,
            observed_at_ms: point.ts,
        });
    }

    fn process_snapshot(
        &mut self,
        snapshot: LiquidityApiSnapshotV1,
        observed_at_ms: i64,
    ) -> anyhow::Result<()> {
        let trades = snapshot
            .snapshot
            .recent_agg_trades
            .iter()
            .filter_map(|trade| {
                Some(SettlementTrade {
                    aggregate_trade_id: i64::try_from(trade.aggregate_trade_id?).ok()?,
                    event_ts_ms: trade.ts.timestamp_millis(),
                    price: trade.price,
                    source: "binance_agg_trade".to_owned(),
                    aggressive_buy: Some(trade.aggressive_buy),
                })
            })
            .collect::<Vec<_>>();
        self.settlement.observe_trades(trades)?;
        self.settlement.dispatch_due(observed_at_ms)?;

        let execution_grade = snapshot.snapshot.is_execution_grade;
        match observe_execution_grade(&mut self.execution_grade, execution_grade) {
            ExecutionGradeTransition::Paused => {
                println!("{}", format_paused_line());
            }
            ExecutionGradeTransition::Resumed => {
                println!("{}", format_resumed_line());
            }
            ExecutionGradeTransition::Unchanged => {}
        }
        if !execution_grade {
            return Ok(());
        }
        let signal_ts_ms = snapshot.generated_at.timestamp_millis();
        let target_ts_ms = window_target_ms(signal_ts_ms);
        let feature_input = feature_observations(
            &snapshot,
            observed_at_ms,
            target_ts_ms,
            self.previous_oi,
            self.latest_oi,
        );
        let zones = plan_zones(
            &snapshot,
            self.config.crowd_entry_forecast.zone_half_width_bps,
        )?;
        for candidate in zones {
            let features = extract_zone_features(
                &feature_input,
                &candidate.band,
                (self.config.crowd_entry_forecast.oi_stale_after_secs as i64).saturating_mul(1_000),
                self.config.crowd_entry_forecast.max_snapshot_age_ms,
            )?;
            let assessment = score_intent(
                &features,
                self.config.crowd_entry_forecast.registration_score,
                self.config.crowd_entry_forecast.conflict_score_gap,
            );
            let source = candidate
                .sources
                .first()
                .copied()
                .context("candidate zone has no source")?;
            let zone_id = ZoneId::new(window_start_ms(signal_ts_ms), candidate.band, source)?;
            if self.recorder.contains_zone_id(zone_id.as_str())
                && !self.forecasts.contains_registered_zone(&zone_id)
            {
                continue;
            }
            let direction = leading_direction(&assessment);
            let display_zone_id = zone_id.clone();
            let draft = ForecastDraft {
                forecast_id: ForecastId::new(&zone_id, direction),
                zone_id,
                zone: candidate.band,
                sources: candidate.sources,
                direction,
                scores: assessment.scores,
                signal_ts_ms,
                window_start_ms: window_start_ms(signal_ts_ms),
                target_ts_ms,
                entry_price: snapshot.snapshot.liquidity_map.current_price,
            };
            let display_draft = draft.clone();
            match self.forecasts.observe(draft, &assessment) {
                ForecastBookUpdate::Registered(registered) => {
                    let advice = estimate_structural_advice(&registered.draft, &features)?;
                    self.settlement.register(
                        &registered,
                        Some(&advice),
                        observed_at_ms,
                        self.config.crowd_entry_forecast.max_settlement_lag_ms,
                    )?;
                    let row = forecast_row(&registered, &assessment, &features, &snapshot)?;
                    self.recorder.append(&row)?;
                    self.advice_recorder.append(&advice)?;
                    let direction = registered.draft.direction;
                    mark_registered(&mut self.zone_display_states, &display_zone_id, direction);
                    println!(
                        "{}",
                        format_registered_block(CrowdEntryDisplayData {
                            draft: &registered.draft,
                            features: &features,
                            assessment: &assessment,
                            advice: Some(&advice),
                            observed_at_ms,
                        })
                    );
                }
                ForecastBookUpdate::Conflict { .. } => {
                    if mark_conflict_once(&mut self.zone_display_states, &display_zone_id) {
                        println!(
                            "{}",
                            format_conflict_block(CrowdEntryDisplayData {
                                draft: &display_draft,
                                features: &features,
                                assessment: &assessment,
                                advice: None,
                                observed_at_ms,
                            })
                        );
                    }
                }
                ForecastBookUpdate::Watching { .. } => {}
                ForecastBookUpdate::PathUpdated { forecast_id } => {
                    if let Some(record) = self.forecasts.get(&forecast_id)
                        && let Some(registered) = record.registered.as_ref()
                    {
                        let frozen = registered.draft.direction;
                        let latest = record.latest_draft.direction;
                        if mark_reversal_once(
                            &mut self.zone_display_states,
                            &display_zone_id,
                            latest,
                        ) {
                            println!(
                                "{}",
                                format_reversal_block(
                                    CrowdEntryDisplayData {
                                        draft: &record.latest_draft,
                                        features: &features,
                                        assessment: &assessment,
                                        advice: None,
                                        observed_at_ms,
                                    },
                                    frozen,
                                )
                            );
                        }
                    }
                }
            }
        }
        Ok(())
    }
}

fn feature_observations(
    snapshot: &LiquidityApiSnapshotV1,
    observed_at_ms: i64,
    target_ts_ms: i64,
    previous_oi: Option<OpenInterestObservation>,
    latest_oi: Option<OpenInterestObservation>,
) -> FeatureObservationsV1 {
    let map = &snapshot.snapshot.liquidity_map;
    let monitor = snapshot.snapshot.monitor.as_ref().or(map.monitor.as_ref());
    let trade_flow = monitor
        .and_then(|monitor| monitor.trade_flow.as_ref())
        .map(|flow| FlowObservationsV1 {
            aggressive_buy_qty_10s: flow.window_10s.aggressive_buy_qty,
            aggressive_sell_qty_10s: flow.window_10s.aggressive_sell_qty,
            aggressive_buy_qty_60s: flow.window_60s.aggressive_buy_qty,
            aggressive_sell_qty_60s: flow.window_60s.aggressive_sell_qty,
            cvd_delta_60s: flow.cvd_delta_60s,
            price_change_60s_bps: flow.price_change_60s_bps,
        });
    let depth = monitor.map(|monitor| {
        let nearest = monitor
            .depth_bands
            .iter()
            .min_by(|left, right| left.band_bps.total_cmp(&right.band_bps));
        DepthObservationsV1 {
            bid_change_pct_30s: nearest.and_then(|band| band.bid_change_pct_30s),
            ask_change_pct_30s: nearest.and_then(|band| band.ask_change_pct_30s),
            pressure: monitor.depth_pressure,
        }
    });
    FeatureObservationsV1 {
        observed_at_ms,
        snapshot_generated_at_ms: snapshot.generated_at.timestamp_millis(),
        target_ts_ms,
        current_price: map.current_price,
        trade_flow,
        depth,
        previous_oi,
        latest_oi,
    }
}

fn leading_direction(assessment: &IntentAssessment) -> ForecastDirection {
    match assessment.disposition {
        IntentDisposition::Short => ForecastDirection::Short,
        IntentDisposition::Long | IntentDisposition::Conflict | IntentDisposition::None => {
            if assessment.scores.short > assessment.scores.long {
                ForecastDirection::Short
            } else {
                ForecastDirection::Long
            }
        }
    }
}

fn forecast_row(
    registered: &crate::crowd_entry::forecast::RegisteredForecast,
    assessment: &IntentAssessment,
    features: &ZoneFeaturesV1,
    snapshot: &LiquidityApiSnapshotV1,
) -> anyhow::Result<ForecastCsvRow> {
    Ok(ForecastCsvRow {
        schema_version: FORECAST_SCHEMA_VERSION.to_owned(),
        feature_version: crate::crowd_entry::features::FEATURE_VERSION.to_owned(),
        intensity_version: assessment.intensity_version.clone(),
        forecast_id: registered.draft.forecast_id.as_str().to_owned(),
        zone_id: registered.draft.zone_id.as_str().to_owned(),
        signal_ts_ms: registered.draft.signal_ts_ms,
        window_start_ms: registered.draft.window_start_ms,
        target_ts_ms: registered.draft.target_ts_ms,
        entry_price: registered.draft.entry_price,
        zone_center: registered.draft.zone.center,
        zone_lower: registered.draft.zone.lower,
        zone_upper: registered.draft.zone.upper,
        zone_sources: registered
            .draft
            .sources
            .iter()
            .map(|source| source.as_str())
            .collect::<Vec<_>>()
            .join("|"),
        direction: registered.draft.direction.as_str().to_owned(),
        long_score: assessment.scores.long,
        short_score: assessment.scores.short,
        confidence: confidence_label(snapshot.snapshot.data_confidence).to_owned(),
        registration_blockers: assessment
            .blockers
            .iter()
            .map(|blocker| blocker.as_str())
            .collect::<Vec<_>>()
            .join("|"),
        long_reason_codes: assessment
            .long_contributions
            .iter()
            .map(|item| item.reason.as_str())
            .collect::<Vec<_>>()
            .join("|"),
        short_reason_codes: assessment
            .short_contributions
            .iter()
            .map(|item| item.reason.as_str())
            .collect::<Vec<_>>()
            .join("|"),
        feature_snapshot_json: serde_json::to_string(features)?,
    })
}

const fn confidence_label(confidence: DataConfidence) -> &'static str {
    match confidence {
        DataConfidence::High => "high",
        DataConfidence::Medium => "medium",
        DataConfidence::Low => "low",
    }
}

fn observe_execution_grade(previous: &mut Option<bool>, current: bool) -> ExecutionGradeTransition {
    let transition = match (*previous, current) {
        (Some(true), false) | (None, false) => ExecutionGradeTransition::Paused,
        (Some(false), true) => ExecutionGradeTransition::Resumed,
        (Some(false), false) | (Some(true), true) | (None, true) => {
            ExecutionGradeTransition::Unchanged
        }
    };
    *previous = Some(current);
    transition
}

fn mark_conflict_once(states: &mut HashMap<ZoneId, ZoneDisplayState>, zone_id: &ZoneId) -> bool {
    let state = states.entry(zone_id.clone()).or_default();
    if state.conflict_reported {
        return false;
    }
    state.conflict_reported = true;
    true
}

fn mark_registered(
    states: &mut HashMap<ZoneId, ZoneDisplayState>,
    zone_id: &ZoneId,
    direction: ForecastDirection,
) {
    let state = states.entry(zone_id.clone()).or_default();
    state.frozen = Some(direction);
    state.reversal_reported = false;
}

fn mark_reversal_once(
    states: &mut HashMap<ZoneId, ZoneDisplayState>,
    zone_id: &ZoneId,
    latest: ForecastDirection,
) -> bool {
    let state = states.entry(zone_id.clone()).or_default();
    let Some(frozen) = state.frozen else {
        return false;
    };
    if latest == frozen || state.reversal_reported {
        return false;
    }
    state.reversal_reported = true;
    true
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use crate::crowd_entry::forecast::{ForecastDirection, ZoneBand, ZoneId, ZoneSource};

    use super::{
        ExecutionGradeTransition, mark_conflict_once, mark_registered, mark_reversal_once,
        observe_execution_grade,
    };

    #[test]
    fn execution_grade_logging_only_changes_on_pause_and_resume() {
        let mut previous = None;

        assert_eq!(
            observe_execution_grade(&mut previous, true),
            ExecutionGradeTransition::Unchanged
        );
        assert_eq!(
            observe_execution_grade(&mut previous, false),
            ExecutionGradeTransition::Paused
        );
        assert_eq!(
            observe_execution_grade(&mut previous, false),
            ExecutionGradeTransition::Unchanged
        );
        assert_eq!(
            observe_execution_grade(&mut previous, true),
            ExecutionGradeTransition::Resumed
        );
        assert_eq!(
            observe_execution_grade(&mut previous, true),
            ExecutionGradeTransition::Unchanged
        );
    }

    #[test]
    fn zone_display_only_emits_first_conflict_and_first_reversal() {
        let zone = ZoneBand::normalized(63_350.0, 5.0).unwrap();
        let zone_id = ZoneId::new(1_200_000, zone, ZoneSource::Round).unwrap();
        let mut states = HashMap::new();

        assert!(mark_conflict_once(&mut states, &zone_id));
        assert!(!mark_conflict_once(&mut states, &zone_id));

        mark_registered(&mut states, &zone_id, ForecastDirection::Long);
        assert!(!mark_reversal_once(
            &mut states,
            &zone_id,
            ForecastDirection::Long,
        ));
        assert!(mark_reversal_once(
            &mut states,
            &zone_id,
            ForecastDirection::Short,
        ));
        assert!(!mark_reversal_once(
            &mut states,
            &zone_id,
            ForecastDirection::Long,
        ));
        assert!(!mark_reversal_once(
            &mut states,
            &zone_id,
            ForecastDirection::Short,
        ));
    }
}
