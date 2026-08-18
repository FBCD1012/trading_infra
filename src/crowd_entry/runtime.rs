use std::{
    collections::HashMap,
    fs,
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};

use anyhow::{Context, ensure};
use chrono::Utc;
use tokio::sync::watch;

use crate::{
    config::{Config, CrowdEntryJointPathMode, SettlementLane},
    crowd_entry::{
        calibration::{
            CalibrationSampleV1, FinalProbabilityEstimateV1, ProbabilityCalibrationModelV1,
            apply_probability_calibration, fit_probability_calibration,
            load_probability_calibration_model, persist_probability_calibration_model,
        },
        client::{CrowdEntryLiquidityClient, open_interest_compatibility_warning},
        conflict_review::{ConflictDecisionConfigV1, OppositeEpisodeConfigV1},
        contract::{
            CandidateEligibilityV1, ContractBook, ContractBookUpdate, ContractCandidate,
            ContractCandidateBatch, ContractId, ProbabilityRegistrationV1,
        },
        contract_recorder::{ContractForecastCsvRow, ContractForecastRecorder},
        display::{
            MonteCarloHeartbeatDisplayV1, MonteCarloHeartbeatStatusV1,
            format_contract_card_with_input, format_exit_line, format_failure_review,
            format_final_probability_heartbeat_line, format_joint_path_freeze_card,
            format_joint_path_settlement_line, format_monte_carlo_settlement_line,
            format_ready_line, format_restored_freeze_card,
        },
        dual_shadow::{
            DualShadowCandidateV1, DualShadowOpportunityStatusV1, DualShadowStateV1,
            ShadowModelKindV1,
        },
        dual_shadow_recorder::DualShadowRecorder,
        failure_analysis::{
            FailureFeatureSnapshotV1, ProbabilityAnalysisSampleV1, ProbabilityAnalysisStoreV1,
        },
        features::{
            DepthObservationsV1, FeatureObservationsV1, FlowObservationsV1,
            OpenInterestObservation, extract_zone_features,
        },
        forecast::{ForecastDirection, ForecastDraft, ForecastId, ZoneBand, ZoneId},
        horizon::SignalHorizonV1,
        input_audit_recorder::{MonteCarloInputAuditCsvRow, MonteCarloInputAuditRecorder},
        joint_path_frame_recorder::JointPathFrameRecorder,
        joint_path_input::{
            JointPathInputLimitsV1, JointPathLiveAdapterV1, JointPathLiveFrameStatusV1,
        },
        joint_path_model::CrowdEntryJointPathArtifactV1,
        joint_path_monte_carlo::{
            JointPathSimulationConfig, simulate_joint_paths_with_path_context,
        },
        joint_path_recorder::JointPathRecorder,
        journal::{
            DualShadowRuntimeStateStore, EventJournal, JointPathRuntimeStateStore,
            RuntimeStateStore, VersionedJournalEventV1,
        },
        monte_carlo::{
            MONTE_CARLO_VERSION, MonteCarloEstimateV1, MonteCarloSimulationConfig,
            simulate_order_flow_with_path_seed, simulate_order_flow_with_seed,
        },
        monte_carlo_input::{
            MonteCarloFlowWindowV1, MonteCarloInputObservationV1, MonteCarloTradeV1,
            build_monte_carlo_input,
        },
        monte_carlo_recorder::{MonteCarloProbabilityCsvRow, MonteCarloProbabilityRecorder},
        path_display_state::{
            CrowdPathDisplayBook, PathDisplayObservationV1, PathDisplayRegistrationV1,
        },
        path_monte_carlo::CrowdPathContextV1,
        path_monte_carlo_recorder::{CrowdPathProbabilityCsvRow, CrowdPathProbabilityRecorder},
        path_recorder::{PathCsvRow, PathRecorder, PathRole},
        probability::CrowdProbabilitiesV1,
        recorder::CrowdEntryOutputLayout,
        runtime_probability::{
            DualShadowRuntimeControllerV1, DualShadowRuntimeFrameV1, DualShadowRuntimeModelInputV1,
            JointPathFrozenSignalV1, JointPathLegacyGateSnapshotV1, JointPathRuntimeControllerV1,
            JointPathRuntimeInputV1, JointPathRuntimeUpdateV1, ProbabilityRuntimeConfigV1,
            ProbabilityRuntimeController, ProbabilityRuntimeInputV1, RawOppositeEvidenceV1,
            RuntimeProbabilityUpdate, joint_path_runtime_seed,
            validate_dual_shadow_sampling_config,
        },
        settlement::{
            CrowdEntryJointPathSettlementResultV1, CrowdEntryMonteCarloSettlementPayload,
            CrowdEntryMonteCarloSettlementResult, CrowdEntryMonteCarloSettlementRuntime,
            DUAL_SHADOW_RESULT_VERSION, JOINT_PATH_RESULT_VERSION,
            validate_signal_relative_payload,
        },
        signal_lifecycle::{
            LifecycleStateV1, LifecycleUpdate, SettledSignalV1, SignalLifecycleConfigV1,
        },
        trade_reservoir::{TradeReservoir, TradeReservoirDiagnosticsV1, TradeReservoirSnapshotV1},
        zones::plan_zones,
    },
    liquidity::{
        domain::types::OrderBookStatus,
        service::{
            AggTradeSnapshot, LiquidityApiEventPayloadV1, LiquidityApiEventV1,
            LiquidityApiSnapshotV1,
        },
    },
    open_interest::OpenInterestSnapshotV1,
    settlement::{SettlementId, SettlementTrade},
};

mod joint_path_processing;
mod path_support;
mod probability_persistence;
mod snapshot_processing;

use path_support::*;
use probability_persistence::*;

#[derive(Debug, Clone, PartialEq, Eq)]
struct ActiveCrowdContractV1 {
    contract_id: String,
    horizon: SignalHorizonV1,
}

#[derive(Debug, Default)]
struct ActiveCrowdContractState {
    current: Option<ActiveCrowdContractV1>,
}

impl ActiveCrowdContractState {
    #[cfg(test)]
    fn current(&self) -> Option<&ActiveCrowdContractV1> {
        self.current.as_ref()
    }

    fn horizon_for_signal(&self, signal_ts_ms: i64) -> anyhow::Result<SignalHorizonV1> {
        self.current
            .as_ref()
            .map(|active| Ok(active.horizon))
            .unwrap_or_else(|| SignalHorizonV1::from_signal(signal_ts_ms))
    }

    fn arm(&mut self, contract_id: String, horizon: SignalHorizonV1) -> anyhow::Result<bool> {
        horizon.validate()?;
        match self.current.as_ref() {
            None => {
                self.current = Some(ActiveCrowdContractV1 {
                    contract_id,
                    horizon,
                });
                Ok(true)
            }
            Some(active) => {
                ensure!(
                    active.contract_id == contract_id && active.horizon == horizon,
                    "cannot replace an active Crowd Entry contract before terminal release"
                );
                Ok(false)
            }
        }
    }

    fn release_if_terminal(&mut self, contract_id: &str, target_ts_ms: i64) -> bool {
        let matches = self.current.as_ref().is_some_and(|active| {
            active.contract_id == contract_id && active.horizon.target_ts_ms == target_ts_ms
        });
        if matches {
            self.current = None;
        }
        matches
    }

    fn release_if_due(&mut self, observed_at_ms: i64) -> bool {
        let due = self
            .current
            .as_ref()
            .is_some_and(|active| observed_at_ms >= active.horizon.target_ts_ms);
        if due {
            self.current = None;
        }
        due
    }
}

struct RuntimeState {
    config: Config,
    recorder: ContractForecastRecorder,
    input_audit_recorder: MonteCarloInputAuditRecorder,
    joint_path_frame_recorder: JointPathFrameRecorder,
    joint_path_live_adapter: JointPathLiveAdapterV1,
    joint_path_probability_controller: JointPathRuntimeControllerV1,
    joint_path_recorder: JointPathRecorder,
    joint_path_runtime_state_store: JointPathRuntimeStateStore,
    dual_shadow_controller: Option<DualShadowRuntimeControllerV1>,
    dual_shadow_recorder: Option<DualShadowRecorder>,
    dual_shadow_runtime_state_store: Option<DualShadowRuntimeStateStore>,
    monte_carlo_recorder: MonteCarloProbabilityRecorder,
    crowd_path_probability_recorder: CrowdPathProbabilityRecorder,
    path_recorder: PathRecorder,
    path_display: CrowdPathDisplayBook,
    restored_paths: HashMap<i64, String>,
    settlement: CrowdEntryMonteCarloSettlementRuntime,
    contracts: ContractBook,
    active_contract: ActiveCrowdContractState,
    trade_reservoir: TradeReservoir,
    monte_carlo_evaluation_gate: EvaluationGate,
    heartbeat_log_gate: EvaluationGate,
    previous_oi: Option<OpenInterestObservation>,
    latest_oi: Option<OpenInterestObservation>,
    probability_controller: ProbabilityRuntimeController,
    probability_journals: ProbabilityRuntimeJournals,
    runtime_state_store: RuntimeStateStore,
    analysis_store: ProbabilityAnalysisStoreV1,
    calibration_model: Option<ProbabilityCalibrationModelV1>,
    calibration_model_path: PathBuf,
    latest_probability: Option<FinalProbabilityEstimateV1>,
    frozen_probability: Option<FinalProbabilityEstimateV1>,
}

#[derive(Debug, Clone)]
struct DualShadowV5ReuseV1 {
    observation_id: String,
    input: crate::crowd_entry::monte_carlo_input::MonteCarloInputV1,
    estimate: MonteCarloEstimateV1,
    final_probability: Option<FinalProbabilityEstimateV1>,
}

struct ProbabilityRuntimeJournals {
    candidate_events_journal: EventJournal,
    probability_paths_journal: EventJournal,
    formal_signals_journal: EventJournal,
    path_events_journal: EventJournal,
    settlements_journal: EventJournal,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AvailabilityTransition {
    Unchanged,
    Degraded,
    Recovered,
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct CrowdEntryMarketReadiness {
    composite_execution_grade: bool,
    orderbook_status: OrderBookStatus,
    orderbook_summary_available: bool,
    orderbook_age_ms: Option<i64>,
    depth_total_latency_ms: Option<i64>,
    snapshot_age_ms: i64,
    current_price: f64,
}

impl CrowdEntryMarketReadiness {
    fn from_snapshot(snapshot: &LiquidityApiSnapshotV1, observed_at_ms: i64) -> Self {
        Self {
            composite_execution_grade: snapshot.snapshot.is_execution_grade,
            orderbook_status: snapshot.snapshot.orderbook_status,
            orderbook_summary_available: snapshot
                .snapshot
                .liquidity_map
                .orderbook_summary
                .is_some(),
            orderbook_age_ms: snapshot.snapshot.latency.max_orderbook_age_ms,
            depth_total_latency_ms: snapshot
                .snapshot
                .latency
                .depth
                .as_ref()
                .and_then(|depth| depth.total_latency_ms),
            snapshot_age_ms: observed_at_ms
                .saturating_sub(snapshot.generated_at.timestamp_millis())
                .max(0),
            current_price: snapshot.snapshot.liquidity_map.current_price,
        }
    }

    fn is_ready(
        self,
        max_signal_latency_ms: i64,
        max_orderbook_age_ms: i64,
        max_snapshot_age_ms: i64,
    ) -> bool {
        let valid_snapshot = self.snapshot_age_ms <= max_snapshot_age_ms
            && self.current_price.is_finite()
            && self.current_price > 0.0;
        let independently_ready_orderbook = self.orderbook_status == OrderBookStatus::Ready
            && self.orderbook_summary_available
            && self
                .orderbook_age_ms
                .is_some_and(|age| age <= max_orderbook_age_ms)
            && self
                .depth_total_latency_ms
                .is_some_and(|latency| latency <= max_signal_latency_ms);
        valid_snapshot && (self.composite_execution_grade || independently_ready_orderbook)
    }
}

const MONTE_CARLO_EVALUATION_INTERVAL_MS: i64 = 5_000;
const MONTE_CARLO_HEARTBEAT_INTERVAL_MS: i64 = 30_000;

fn dual_shadow_session(timestamp_ms: i64) -> &'static str {
    let hour = timestamp_ms.div_euclid(3_600_000).rem_euclid(24);
    match hour {
        0..=7 => "asia",
        8..=15 => "europe",
        _ => "us",
    }
}

fn dual_shadow_volatility_bucket(realized_volatility: f64) -> &'static str {
    if realized_volatility < 0.001 {
        "low"
    } else if realized_volatility < 0.003 {
        "medium"
    } else {
        "high"
    }
}

#[derive(Debug, Default)]
struct EvaluationGate {
    last_run_at_ms: Option<i64>,
}

impl EvaluationGate {
    fn should_run(&mut self, observed_at_ms: i64, interval_ms: i64) -> bool {
        let should_run = self.last_run_at_ms.is_none_or(|last| {
            observed_at_ms < last || observed_at_ms.saturating_sub(last) >= interval_ms
        });
        if should_run {
            self.last_run_at_ms = Some(observed_at_ms);
        }
        should_run
    }
}

fn load_joint_path_probability_controller(
    config: &Config,
    now_ms: i64,
) -> anyhow::Result<JointPathRuntimeControllerV1> {
    let mode = config.crowd_entry_forecast.joint_path_mode;
    if mode == CrowdEntryJointPathMode::Off {
        return JointPathRuntimeControllerV1::new(mode, None, now_ms);
    }
    let artifact_path = PathBuf::from(config.crowd_entry_forecast.joint_path_artifact_path.trim());
    let artifact = fs::read(&artifact_path)
        .with_context(|| {
            format!(
                "failed to read Crowd Entry joint-path artifact at {}",
                artifact_path.display()
            )
        })
        .and_then(|bytes| {
            serde_json::from_slice::<CrowdEntryJointPathArtifactV1>(&bytes).with_context(|| {
                format!(
                    "failed to decode Crowd Entry joint-path artifact at {}",
                    artifact_path.display()
                )
            })
        });
    match (mode, artifact) {
        (CrowdEntryJointPathMode::Shadow, Ok(artifact)) => {
            match JointPathRuntimeControllerV1::new(mode, Some(artifact), now_ms) {
                Ok(controller) => Ok(controller),
                Err(error) => {
                    eprintln!("[v6影子] 联合路径模型不可用 · {error:#}");
                    JointPathRuntimeControllerV1::new(mode, None, now_ms)
                }
            }
        }
        (CrowdEntryJointPathMode::Shadow, Err(error)) => {
            eprintln!("[v6影子] 联合路径模型未加载 · {error:#}");
            JointPathRuntimeControllerV1::new(mode, None, now_ms)
        }
        (CrowdEntryJointPathMode::Formal, Ok(artifact)) => {
            JointPathRuntimeControllerV1::new(mode, Some(artifact), now_ms)
                .context("Crowd Entry v6 formal mode rejected the configured artifact")
        }
        (CrowdEntryJointPathMode::Formal, Err(error)) => Err(error).context(
            "Crowd Entry v6 formal mode requires one accepted, compatible artifact; v5 fallback is disabled",
        ),
        (CrowdEntryJointPathMode::Off, _) => unreachable!("off mode returned before artifact load"),
    }
}

fn restore_joint_path_runtime(
    mode: CrowdEntryJointPathMode,
    controller: &mut JointPathRuntimeControllerV1,
    settlement: &mut CrowdEntryMonteCarloSettlementRuntime,
    state_store: &JointPathRuntimeStateStore,
    now_ms: i64,
    max_lag_ms: i64,
) -> anyhow::Result<Option<JointPathFrozenSignalV1>> {
    let stored = state_store.load()?;
    let mut pending = settlement.pending_joint_path_signals()?;
    ensure!(
        pending.len() <= 1,
        "multiple Crowd Entry v6 freezes are pending simultaneously"
    );
    let pending = pending.pop();
    if mode != CrowdEntryJointPathMode::Formal {
        ensure!(
            stored.is_none() && pending.is_none(),
            "a pending Crowd Entry v6 formal freeze requires joint_path_mode=formal"
        );
        return Ok(None);
    }
    let signal = match (stored, pending) {
        (Some(stored), Some(pending)) => {
            ensure!(
                stored == pending,
                "joint-path runtime state disagrees with the settlement kernel"
            );
            stored
        }
        (Some(stored), None) => {
            if settlement
                .acknowledged_joint_path_result(&stored.signal_id)?
                .is_some()
            {
                state_store.save(None)?;
                return Ok(None);
            }
            settlement.register_joint_path(&stored, now_ms, max_lag_ms)?;
            stored
        }
        (None, Some(pending)) => {
            state_store.save(Some(&pending))?;
            pending
        }
        (None, None) => return Ok(None),
    };
    controller.restore_frozen(signal.clone())?;
    Ok(Some(signal))
}

fn reconcile_dual_shadow_runtime(
    state: &DualShadowStateV1,
    recorder: &mut DualShadowRecorder,
    settlement: &mut CrowdEntryMonteCarloSettlementRuntime,
    now_ms: i64,
    max_lag_ms: i64,
) -> anyhow::Result<()> {
    for freeze in [state.v5_first_ready.as_ref(), state.v6_first_ready.as_ref()]
        .into_iter()
        .flatten()
    {
        recorder.append_first_ready(freeze)?;
        settlement.register_dual_shadow_first_ready(freeze, now_ms, max_lag_ms)?;
    }
    if let Some(comparison) = state.comparison.as_ref() {
        recorder.append_comparison(comparison)?;
        settlement.register_dual_shadow_comparison(comparison, now_ms, max_lag_ms)?;
    }
    Ok(())
}

pub async fn run(config: Config, liquidity_url: String, output_dir: PathBuf) -> anyhow::Result<()> {
    ensure!(
        !config.crowd_entry_forecast.allow_paper && !config.crowd_entry_forecast.allow_live,
        "crowd-entry forecast is research-only; Paper/Live flags must remain false"
    );
    config
        .crowd_entry_forecast
        .validate_probability_boundaries()?;
    validate_dual_shadow_sampling_config(&config.crowd_entry_forecast)?;
    let mut joint_path_probability_controller =
        load_joint_path_probability_controller(&config, Utc::now().timestamp_millis())?;
    let layout = CrowdEntryOutputLayout::resolve(&output_dir, &config)?;
    let runtime_state_store = RuntimeStateStore::new(&layout.runtime_state_json)?;
    let joint_path_runtime_state_store =
        JointPathRuntimeStateStore::new(&layout.joint_path_runtime_state_json)?;
    let dual_shadow_runtime_state_store = config
        .crowd_entry_forecast
        .dual_shadow_sampling_enabled
        .then(|| DualShadowRuntimeStateStore::new(&layout.dual_shadow_runtime_state_json))
        .transpose()?;
    let dual_shadow_controller = dual_shadow_runtime_state_store
        .as_ref()
        .map(|store| {
            DualShadowRuntimeControllerV1::new(&config.crowd_entry_forecast, store.load()?)
        })
        .transpose()?;
    let restored_lifecycle = runtime_state_store
        .load()?
        .unwrap_or(LifecycleStateV1::Idle);
    let mut probability_controller = ProbabilityRuntimeController::from_state(
        probability_runtime_config(&config),
        restored_lifecycle,
    )?;
    let mut probability_journals = ProbabilityRuntimeJournals {
        candidate_events_journal: EventJournal::open(&layout.candidate_events_jsonl)?,
        probability_paths_journal: EventJournal::open(&layout.probability_paths_jsonl)?,
        formal_signals_journal: EventJournal::open(&layout.formal_signals_jsonl)?,
        path_events_journal: EventJournal::open(&layout.path_events_jsonl)?,
        settlements_journal: EventJournal::open(&layout.settlements_jsonl)?,
    };
    let client = CrowdEntryLiquidityClient::new(&liquidity_url)?;
    let shutdown = tokio::signal::ctrl_c();
    tokio::pin!(shutdown);
    let health = tokio::select! {
        result = client.wait_until_healthy(Duration::from_millis(500)) => result?,
        signal = &mut shutdown => {
            signal.context("failed to listen for Ctrl-C")?;
            println!("{}", format_exit_line());
            return Ok(());
        }
    };
    if let Some(warning) = open_interest_compatibility_warning(&health) {
        eprintln!("[OI兼容] {warning}");
    }
    let recorder = ContractForecastRecorder::open(&layout.forecasts_csv)?;
    let input_audit_recorder =
        MonteCarloInputAuditRecorder::open(&layout.monte_carlo_input_snapshots_csv)?;
    let joint_path_frame_recorder = JointPathFrameRecorder::open(&layout.joint_market_frames_csv)?;
    let mut joint_path_recorder = JointPathRecorder::open(
        &layout.joint_path_estimates_csv,
        &layout.joint_path_settlements_csv,
    )?;
    let mut dual_shadow_recorder = config
        .crowd_entry_forecast
        .dual_shadow_sampling_enabled
        .then(|| DualShadowRecorder::open(&layout))
        .transpose()?;
    let monte_carlo_recorder =
        MonteCarloProbabilityRecorder::open(&layout.monte_carlo_probabilities_csv)?;
    let crowd_path_probability_recorder =
        CrowdPathProbabilityRecorder::open(&layout.crowd_path_probabilities_csv)?;
    let path_recorder = PathRecorder::open(&layout.paths_csv)?;
    let analysis_store = ProbabilityAnalysisStoreV1::open(
        &layout.probability_analysis_samples_csv,
        &layout.failure_patterns_json,
    )?;
    let calibration_samples = calibration_samples(analysis_store.samples());
    let fitted_calibration = fit_probability_calibration(&calibration_samples)?;
    let persisted_calibration =
        match load_probability_calibration_model(&layout.probability_calibration_json) {
            Ok(model) => {
                model.filter(|model| model.eligible_settlement_count <= calibration_samples.len())
            }
            Err(error) => {
                eprintln!("[校准] 已忽略不可用的历史校准模型 · {error:#}");
                None
            }
        };
    let calibration_model = fitted_calibration.or(persisted_calibration);
    if let Some(model) = calibration_model.as_ref() {
        persist_probability_calibration_model(&layout.probability_calibration_json, model)?;
    }
    let mut settlement = if config.crowd_entry_forecast.dual_shadow_sampling_enabled {
        CrowdEntryMonteCarloSettlementRuntime::open_with_joint_path_and_dual_shadow(
            &layout.settlement_database,
            &layout.monte_carlo_settlements_csv,
            &layout.crowd_path_settlements_csv,
            &layout.joint_path_estimates_csv,
            &layout.joint_path_settlements_csv,
            &layout,
            &config,
        )?
    } else {
        CrowdEntryMonteCarloSettlementRuntime::open_with_joint_path(
            &layout.settlement_database,
            &layout.monte_carlo_settlements_csv,
            &layout.crowd_path_settlements_csv,
            &layout.joint_path_estimates_csv,
            &layout.joint_path_settlements_csv,
            &config,
        )?
    };
    let bootstrap_now_ms = Utc::now().timestamp_millis();
    if let (Some(controller), Some(recorder)) = (
        dual_shadow_controller.as_ref(),
        dual_shadow_recorder.as_mut(),
    ) {
        reconcile_dual_shadow_runtime(
            controller.state(),
            recorder,
            &mut settlement,
            bootstrap_now_ms,
            config.crowd_entry_forecast.max_settlement_lag_ms,
        )?;
    }
    let restored_joint_path_signal = restore_joint_path_runtime(
        config.crowd_entry_forecast.joint_path_mode,
        &mut joint_path_probability_controller,
        &mut settlement,
        &joint_path_runtime_state_store,
        bootstrap_now_ms,
        config.crowd_entry_forecast.max_settlement_lag_ms,
    )?;
    if let Some(signal) = restored_joint_path_signal.as_ref() {
        joint_path_recorder.append_frozen(signal)?;
    }
    let restored_formal_signal = match probability_controller.lifecycle().state() {
        LifecycleStateV1::FormalFrozen(signal) => Some(signal.clone()),
        LifecycleStateV1::Idle
        | LifecycleStateV1::Candidate(_)
        | LifecycleStateV1::ConflictReview(_)
        | LifecycleStateV1::DataHold(_)
        | LifecycleStateV1::Cancelled(_)
        | LifecycleStateV1::Settled(_) => None,
    };
    if let Some(signal) = restored_formal_signal
        && let Some(stored) = acknowledged_restored_result(&settlement, &signal)?
    {
        let result: CrowdEntryMonteCarloSettlementResult =
            serde_json::from_value(stored.result_json)
                .context("invalid restored Crowd Entry Monte Carlo result")?;
        record_acknowledged_probability_settlement(
            &mut probability_controller,
            &mut probability_journals,
            &runtime_state_store,
            &result,
        )?;
    }
    handoff_due_probability_signal(
        &mut probability_controller,
        &mut probability_journals,
        &runtime_state_store,
        bootstrap_now_ms,
    )?;
    let pending_payloads = settlement.pending_payloads()?;
    let restored_display_payload =
        select_newest_unexpired_payload(&pending_payloads, bootstrap_now_ms).cloned();
    let restored_frozen_probability = pending_payloads
        .iter()
        .filter_map(|payload| {
            payload
                .final_probability
                .as_ref()
                .filter(|probability| probability.simulation_version == MONTE_CARLO_VERSION)
                .map(|probability| (payload.signal_ts_ms, probability.clone()))
        })
        .max_by_key(|(signal_ts_ms, _)| *signal_ts_ms)
        .map(|(_, probability)| probability);
    let mut path_display = CrowdPathDisplayBook::default();
    let mut restored_paths = HashMap::new();
    let mut active_contract = ActiveCrowdContractState::default();
    restore_pending_path_tracking(
        &mut active_contract,
        &mut path_display,
        &mut restored_paths,
        pending_payloads,
        bootstrap_now_ms,
    )?;
    let bootstrap = client.fetch_snapshot().await?;
    ensure!(
        bootstrap.symbol == config.futures_pair,
        "liquidity symbol {} does not match configured {}",
        bootstrap.symbol,
        config.futures_pair
    );

    println!("{}", format_ready_line(&health.symbol, &layout.output_dir));
    if let Some(payload) = restored_display_payload.as_ref()
        && let Some(card) =
            format_restored_freeze_card(&health.symbol, payload, Utc::now().timestamp_millis())
    {
        println!("{card}");
    }
    if let Some(signal) = restored_joint_path_signal.as_ref() {
        println!("{}", format_joint_path_freeze_card(&health.symbol, signal));
    }
    let mut state = RuntimeState {
        config: config.clone(),
        recorder,
        input_audit_recorder,
        joint_path_frame_recorder,
        joint_path_live_adapter: JointPathLiveAdapterV1::new(format!(
            "crowd-entry-live-{}-{}",
            bootstrap.generated_at.timestamp_millis(),
            std::process::id()
        ))?,
        joint_path_probability_controller,
        joint_path_recorder,
        joint_path_runtime_state_store,
        dual_shadow_controller,
        dual_shadow_recorder,
        dual_shadow_runtime_state_store,
        monte_carlo_recorder,
        crowd_path_probability_recorder,
        path_recorder,
        path_display,
        restored_paths,
        settlement,
        contracts: ContractBook::default(),
        active_contract,
        trade_reservoir: TradeReservoir::default(),
        monte_carlo_evaluation_gate: EvaluationGate::default(),
        heartbeat_log_gate: EvaluationGate::default(),
        previous_oi: None,
        latest_oi: None,
        probability_controller,
        probability_journals,
        runtime_state_store,
        analysis_store,
        calibration_model,
        calibration_model_path: layout.probability_calibration_json.clone(),
        latest_probability: None,
        frozen_probability: restored_frozen_probability,
    };
    state.process_snapshot(bootstrap, Utc::now().timestamp_millis())?;

    // Crowd Entry only needs the newest complete liquidity snapshot.  A FIFO here
    // can never recover after an expensive Monte Carlo cycle because snapshots
    // arrive faster than stale ones can be drained.
    let (sender, mut receiver) = watch::channel(None);
    let event_task = spawn_event_forwarder(client, sender);

    loop {
        tokio::select! {
            signal = &mut shutdown => {
                signal.context("failed to listen for Ctrl-C")?;
                event_task.abort();
                println!("{}", format_exit_line());
                return Ok(());
            }
            changed = receiver.changed() => {
                if changed.is_err() {
                    event_task.abort();
                    anyhow::bail!("crowd-entry event input stopped unexpectedly");
                }
                let message = receiver.borrow_and_update().clone();
                let Some(message) = message else {
                    continue;
                };
                state.process_event((*message).clone(), Utc::now().timestamp_millis())?;
            }
        }
    }
}

fn replace_latest_event<T>(sender: &watch::Sender<Option<Arc<T>>>, event: T) {
    sender.send_replace(Some(Arc::new(event)));
}

fn spawn_event_forwarder(
    client: CrowdEntryLiquidityClient,
    sender: watch::Sender<Option<Arc<LiquidityApiEventV1>>>,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut unavailable = false;
        loop {
            let stream_sender = sender.clone();
            let mut received_event = false;
            let _stream_exit = client
                .consume_events(|event| {
                    received_event = true;
                    if matches!(
                        &event.payload,
                        LiquidityApiEventPayloadV1::SnapshotUpdated { .. }
                    ) {
                        replace_latest_event(&stream_sender, event);
                    }
                    Ok(())
                })
                .await;
            if sender.is_closed() {
                return;
            }
            match observe_stream_cycle(&mut unavailable, received_event) {
                AvailabilityTransition::Degraded => {
                    eprintln!("[暂停] 行情事件流中断 · 正在重连");
                }
                AvailabilityTransition::Recovered => {
                    println!("[恢复] 行情事件流已恢复");
                }
                AvailabilityTransition::Unchanged => {}
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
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

    fn update_open_interest(&mut self, snapshot: &OpenInterestSnapshotV1) {
        update_open_interest_history(&mut self.previous_oi, &mut self.latest_oi, snapshot);
    }
}

fn update_open_interest_history(
    previous: &mut Option<OpenInterestObservation>,
    latest: &mut Option<OpenInterestObservation>,
    snapshot: &OpenInterestSnapshotV1,
) {
    let (Some(value), Some(observed_at)) = (snapshot.value, snapshot.observed_at) else {
        return;
    };
    let observed_at_ms = observed_at.timestamp_millis();
    if latest.is_some_and(|latest| observed_at_ms <= latest.observed_at_ms) {
        return;
    }
    *previous = *latest;
    *latest = Some(OpenInterestObservation {
        value,
        observed_at_ms,
    });
}

#[cfg(test)]
mod tests {
    use std::{collections::HashMap, fs};

    use chrono::{TimeZone, Utc};

    use crate::{
        config::{Config, SettlementLane},
        crowd_entry::{
            advice::EventContractDirection,
            contract::{
                CandidateEligibilityV1, ContractBook, ContractBookUpdate, ContractCandidate,
                ContractCandidateBatch, ContractId,
            },
            features::ZoneFeaturesV1,
            forecast::{
                ForecastDirection, ForecastDraft, ForecastId, ZoneBand, ZoneId, ZoneSource,
            },
            journal::{EventJournal, RuntimeStateStore},
            monte_carlo::{MonteCarloEstimateV1, MonteCarloParameterSnapshotV1},
            monte_carlo_input::{MonteCarloInputObservationV1, build_monte_carlo_input},
            path_display_state::{CrowdPathDisplayBook, PathDisplayObservationV1},
            path_monte_carlo::{CrowdPathCounts, CrowdPathOutcome},
            probability::CrowdProbabilitiesV1,
            runtime_probability::{ProbabilityRuntimeController, RuntimeProbabilityUpdate},
            settlement::{
                CrowdEntryMonteCarloSettlementPayload, CrowdEntryMonteCarloSettlementRuntime,
                resolve_crowd_entry_monte_carlo_payload,
            },
            signal_lifecycle::{
                FormalSignalV1, LifecycleStateV1, LifecycleUpdate, ProbabilityObservationV1,
            },
            trade_reservoir::TradeReservoir,
        },
        liquidity::domain::types::{DepthPressure, OrderBookStatus},
        liquidity::service::AggTradeSnapshot,
        settlement::{SettlementEvidence, SettlementId, SettlementTrade},
    };

    use super::{
        ActiveCrowdContractState, ActiveCrowdContractV1, AvailabilityTransition,
        CrowdEntryMarketReadiness, EvaluationGate, ProbabilityRuntimeJournals,
        accumulate_snapshot_trades, acknowledged_restored_result, commit_candidate_snapshot,
        crowd_path_context, directional_probability_primary, executable_depth_qty,
        handoff_due_probability_signal, joint_path_primary_direction_from_flow,
        monte_carlo_heartbeat_display, observe_availability, observe_stream_cycle,
        path_display_registration, probability_observation_identity, probability_runtime_config,
        record_acknowledged_probability_settlement, replace_latest_event,
        restore_pending_path_tracking, restored_formal_contract_ids, restored_path_contract,
        select_newest_unexpired_payload, signal_relative_price_geometry,
        update_open_interest_history,
    };

    #[test]
    fn latest_event_mailbox_discards_superseded_backlog() {
        let (sender, receiver) = tokio::sync::watch::channel(None);

        replace_latest_event(&sender, 1_u64);
        replace_latest_event(&sender, 2_u64);
        replace_latest_event(&sender, 3_u64);

        assert_eq!(receiver.borrow().as_deref(), Some(&3));
    }

    #[test]
    fn monte_carlo_evaluation_gate_limits_recalculation_frequency() {
        let mut gate = EvaluationGate::default();

        assert!(gate.should_run(1_000, 5_000));
        assert!(!gate.should_run(5_999, 5_000));
        assert!(gate.should_run(6_000, 5_000));
        assert!(!gate.should_run(6_001, 5_000));
        assert!(gate.should_run(500, 5_000));
    }

    #[test]
    fn monte_carlo_heartbeat_gate_emits_at_thirty_second_intervals() {
        let mut gate = EvaluationGate::default();

        assert!(gate.should_run(1_000, 30_000));
        assert!(!gate.should_run(30_999, 30_000));
        assert!(gate.should_run(31_000, 30_000));
    }

    #[test]
    fn frozen_lifecycle_heartbeat_uses_frozen_probabilities() {
        let state = LifecycleStateV1::FormalFrozen(frozen_signal_with_identity(
            1_500_000,
            2_100_000,
            "1500000:high_volume_node:11051:5000:1500000",
        ));

        let display = monte_carlo_heartbeat_display(&state);

        assert_eq!(display.p_up, Some(0.59));
        assert_eq!(display.p_down, Some(0.41));
        assert_eq!(
            display.status,
            crate::crowd_entry::display::MonteCarloHeartbeatStatusV1::FrozenAwaitingSettlement
        );
    }

    #[test]
    fn frozen_runtime_heartbeat_ignores_newer_live_probability() {
        let state = LifecycleStateV1::FormalFrozen(frozen_signal_with_identity(
            1_500_000,
            2_100_000,
            "1500000:high_volume_node:11051:5000:1500000",
        ));
        let live =
            crate::crowd_entry::calibration::apply_probability_calibration(0.52, None, 4).unwrap();
        let frozen =
            crate::crowd_entry::calibration::apply_probability_calibration(0.94, None, 4).unwrap();

        let line =
            super::format_runtime_probability_heartbeat_line(&state, Some(&live), Some(&frozen));

        assert!(line.contains("UP 94.0% / DOWN 6.0%"), "{line}");
        assert!(line.contains("阶段=冻结待结算"), "{line}");
        assert!(!line.contains("UP 52.0%"), "{line}");
    }

    #[test]
    fn shared_snapshot_advances_local_oi_history_once_per_new_point() {
        let first_at = Utc.timestamp_millis_opt(1_800_000).single().unwrap();
        let second_at = Utc.timestamp_millis_opt(1_805_000).single().unwrap();
        let mut previous = None;
        let mut latest = None;

        update_open_interest_history(
            &mut previous,
            &mut latest,
            &crate::open_interest::OpenInterestSnapshotV1 {
                value: Some(10_000.0),
                observed_at: Some(first_at),
                age_ms: Some(500),
                fresh: true,
                last_error: None,
                ..Default::default()
            },
        );
        update_open_interest_history(
            &mut previous,
            &mut latest,
            &crate::open_interest::OpenInterestSnapshotV1 {
                value: Some(10_050.0),
                observed_at: Some(second_at),
                age_ms: Some(500),
                fresh: true,
                last_error: None,
                ..Default::default()
            },
        );

        assert_eq!(previous.unwrap().value, 10_000.0);
        assert_eq!(latest.unwrap().value, 10_050.0);
    }

    #[test]
    fn first_signal_arms_one_active_crowd_contract() {
        let mut state = ActiveCrowdContractState::default();
        let horizon = crate::crowd_entry::horizon::SignalHorizonV1::from_signal(1_623_456).unwrap();

        assert!(state.arm("contract-a".to_owned(), horizon).unwrap());
        assert_eq!(
            state.current(),
            Some(&ActiveCrowdContractV1 {
                contract_id: "contract-a".to_owned(),
                horizon,
            })
        );
    }

    #[test]
    fn later_signals_reuse_the_active_horizon_without_rearming() {
        let mut state = ActiveCrowdContractState::default();
        let horizon = crate::crowd_entry::horizon::SignalHorizonV1::from_signal(1_623_456).unwrap();
        let mut arm_count = usize::from(state.arm("contract-a".to_owned(), horizon).unwrap());

        let reused = state.horizon_for_signal(1_700_000).unwrap();
        arm_count += usize::from(state.arm("contract-a".to_owned(), reused).unwrap());

        assert_eq!(reused, horizon);
        assert_eq!(arm_count, 1);
    }

    #[test]
    fn only_the_matching_terminal_result_releases_the_active_contract() {
        let mut state = ActiveCrowdContractState::default();
        let horizon = crate::crowd_entry::horizon::SignalHorizonV1::from_signal(1_623_456).unwrap();
        state.arm("contract-a".to_owned(), horizon).unwrap();

        assert!(!state.release_if_terminal("other-contract", horizon.target_ts_ms));
        assert!(!state.release_if_terminal("contract-a", horizon.target_ts_ms + 1));
        assert!(state.current().is_some());
        assert!(state.release_if_terminal("contract-a", horizon.target_ts_ms));
        assert!(state.current().is_none());
    }

    #[test]
    fn acknowledged_settlement_persists_the_terminal_probability_state() {
        let root = std::env::temp_dir().join(format!(
            "crowd-entry-lifecycle-settlement-{}-{}",
            std::process::id(),
            Utc::now().timestamp_nanos_opt().unwrap_or_default()
        ));
        fs::create_dir_all(&root).unwrap();
        let payload = restored_payload_with_path();
        let state = LifecycleStateV1::FormalFrozen(frozen_signal_with_identity(
            payload.signal_ts_ms,
            payload.target_ts_ms,
            "1500000:high_volume_node:11051:5000:1500000",
        ));
        let mut controller = ProbabilityRuntimeController::from_state(
            probability_runtime_config(&Config::default()),
            state,
        )
        .unwrap();
        let mut journals = ProbabilityRuntimeJournals {
            candidate_events_journal: EventJournal::open(&root.join("candidate.jsonl")).unwrap(),
            probability_paths_journal: EventJournal::open(&root.join("paths.jsonl")).unwrap(),
            formal_signals_journal: EventJournal::open(&root.join("signals.jsonl")).unwrap(),
            path_events_journal: EventJournal::open(&root.join("path-events.jsonl")).unwrap(),
            settlements_journal: EventJournal::open(&root.join("settlements.jsonl")).unwrap(),
        };
        let state_store = RuntimeStateStore::new(&root.join("runtime-state.json")).unwrap();

        let result = settlement_result_for_payload(&payload);
        let update = record_acknowledged_probability_settlement(
            &mut controller,
            &mut journals,
            &state_store,
            &result,
        )
        .unwrap();

        assert!(matches!(
            update,
            RuntimeProbabilityUpdate::Lifecycle(LifecycleUpdate::Settled(_))
        ));
        assert!(matches!(
            state_store.load().unwrap(),
            Some(LifecycleStateV1::Settled(_))
        ));
        assert!(
            fs::read_to_string(root.join("settlements.jsonl"))
                .unwrap()
                .contains("formal_signal_settled")
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn old_acknowledgement_does_not_settle_the_current_frozen_signal() {
        let root = std::env::temp_dir().join(format!(
            "crowd-entry-old-ack-{}-{}",
            std::process::id(),
            Utc::now().timestamp_nanos_opt().unwrap_or_default()
        ));
        fs::create_dir_all(&root).unwrap();
        let current = frozen_signal_with_identity(
            2_200_000,
            2_800_000,
            "2200000:high_volume_node:11051:5000:2200000",
        );
        let mut controller = ProbabilityRuntimeController::from_state(
            probability_runtime_config(&Config::default()),
            LifecycleStateV1::FormalFrozen(current.clone()),
        )
        .unwrap();
        let mut journals = ProbabilityRuntimeJournals {
            candidate_events_journal: EventJournal::open(&root.join("candidate.jsonl")).unwrap(),
            probability_paths_journal: EventJournal::open(&root.join("paths.jsonl")).unwrap(),
            formal_signals_journal: EventJournal::open(&root.join("signals.jsonl")).unwrap(),
            path_events_journal: EventJournal::open(&root.join("path-events.jsonl")).unwrap(),
            settlements_journal: EventJournal::open(&root.join("settlements.jsonl")).unwrap(),
        };
        let state_store = RuntimeStateStore::new(&root.join("runtime-state.json")).unwrap();
        let old_result = settlement_result_for_payload(&restored_payload_with_path());

        record_acknowledged_probability_settlement(
            &mut controller,
            &mut journals,
            &state_store,
            &old_result,
        )
        .unwrap();

        assert_eq!(controller.lifecycle().formal_signal(), Some(&current));
        assert_eq!(
            state_store.load().unwrap(),
            Some(LifecycleStateV1::FormalFrozen(current))
        );
        assert!(
            fs::read_to_string(root.join("settlements.jsonl"))
                .unwrap()
                .contains(&old_result.settlement_id)
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn due_signal_handoff_persists_idle_state_and_keeps_settlement_pending() {
        let root = std::env::temp_dir().join(format!(
            "crowd-entry-handoff-{}-{}",
            std::process::id(),
            Utc::now().timestamp_nanos_opt().unwrap_or_default()
        ));
        fs::create_dir_all(&root).unwrap();
        let signal = frozen_signal_with_identity(
            1_500_000,
            2_100_000,
            "1500000:high_volume_node:11051:5000:1500000",
        );
        let mut controller = ProbabilityRuntimeController::from_state(
            probability_runtime_config(&Config::default()),
            LifecycleStateV1::FormalFrozen(signal),
        )
        .unwrap();
        let mut journals = ProbabilityRuntimeJournals {
            candidate_events_journal: EventJournal::open(&root.join("candidate.jsonl")).unwrap(),
            probability_paths_journal: EventJournal::open(&root.join("paths.jsonl")).unwrap(),
            formal_signals_journal: EventJournal::open(&root.join("signals.jsonl")).unwrap(),
            path_events_journal: EventJournal::open(&root.join("path-events.jsonl")).unwrap(),
            settlements_journal: EventJournal::open(&root.join("settlements.jsonl")).unwrap(),
        };
        let state_store = RuntimeStateStore::new(&root.join("runtime-state.json")).unwrap();

        assert!(
            !handoff_due_probability_signal(
                &mut controller,
                &mut journals,
                &state_store,
                2_099_999,
            )
            .unwrap()
        );
        assert!(
            handoff_due_probability_signal(
                &mut controller,
                &mut journals,
                &state_store,
                2_100_000,
            )
            .unwrap()
        );

        assert!(matches!(
            controller.lifecycle().state(),
            LifecycleStateV1::Idle
        ));
        assert_eq!(state_store.load().unwrap(), Some(LifecycleStateV1::Idle));
        let handoffs = fs::read_to_string(root.join("signals.jsonl")).unwrap();
        assert!(handoffs.contains("formal_signal_handed_off_to_settlement"));
        assert!(!root.join("settlements.jsonl").exists());
        fs::remove_dir_all(root).unwrap();
    }

    fn frozen_signal_with_identity(
        formal_signal_ts_ms: i64,
        formal_target_ts_ms: i64,
        observation_id: &str,
    ) -> FormalSignalV1 {
        let probabilities = ProbabilityObservationV1 {
            observation_id: observation_id.to_owned(),
            observed_at_ms: formal_signal_ts_ms,
            entry_price: 100_000.0,
            crowd_probabilities: CrowdProbabilitiesV1::new(0.64, 0.24, 0.12).unwrap(),
            p_up: 0.59,
            p_down: 0.41,
            p_up_conservative: 0.56,
            p_down_conservative: 0.38,
            p_up_batch_agreement: 0.90,
            p_down_batch_agreement: 0.10,
            market_transmission: true,
            data_ready: true,
            structure_valid: true,
            opposite_event_id: None,
        };
        FormalSignalV1 {
            lifecycle_version: "crowd_entry_signal_lifecycle.v1".to_owned(),
            signal_id: format!("crowd-entry-formal:v1:{formal_signal_ts_ms}:{formal_target_ts_ms}"),
            candidate_id: format!("crowd-entry-candidate:{observation_id}"),
            crowd_direction: ForecastDirection::Long,
            recommended_direction: EventContractDirection::Up,
            signal_ts_ms: formal_signal_ts_ms,
            target_ts_ms: formal_target_ts_ms,
            entry_price: 100_000.0,
            probabilities,
        }
    }

    #[test]
    fn legacy_frozen_signal_recovers_exact_contract_identity() {
        let signal = frozen_signal_with_identity(
            1_500_078,
            2_100_078,
            "1500000:high_volume_node:11051:5000:1500078",
        );

        let ids = restored_formal_contract_ids(&signal);

        assert_eq!(
            ids,
            vec![
                ContractId::new(1_500_078, 2_100_078),
                ContractId::new(1_500_000, 2_100_000),
            ]
        );
    }

    #[test]
    fn malformed_legacy_identity_does_not_create_fallback_contract() {
        let signal = frozen_signal_with_identity(1_500_078, 2_100_078, "malformed-observation-id");

        assert_eq!(
            restored_formal_contract_ids(&signal),
            vec![ContractId::new(1_500_078, 2_100_078)]
        );
    }

    #[test]
    fn legacy_frozen_state_finds_its_acknowledged_settlement() {
        let root = std::env::temp_dir().join(format!(
            "crowd-entry-legacy-recovery-{}-{}",
            std::process::id(),
            Utc::now().timestamp_nanos_opt().unwrap_or_default()
        ));
        fs::create_dir_all(&root).unwrap();
        let mut book = ContractBook::default();
        let mut updates = commit_candidate_snapshot(&mut book, vec![candidate(100_000.0)]).unwrap();
        let ContractBookUpdate::Registered(registered) = updates.remove(0) else {
            panic!("expected registered contract");
        };
        let config = Config::default();
        let mut settlement = CrowdEntryMonteCarloSettlementRuntime::open(
            root.join("settlement.sqlite3"),
            root.join("settlements.csv"),
            root.join("path-settlements.csv"),
            &config,
        )
        .unwrap();
        settlement
            .register(&registered, registered.signal_ts_ms, 5_000)
            .unwrap();
        settlement
            .observe_trades([SettlementTrade {
                aggregate_trade_id: 1,
                event_ts_ms: registered.target_ts_ms + 1,
                price: registered.entry_price + 100.0,
                source: "binance_agg_trade".to_owned(),
                aggressive_buy: Some(true),
            }])
            .unwrap();
        settlement
            .dispatch_due(registered.target_ts_ms + 2)
            .unwrap();
        let signal = frozen_signal_with_identity(
            registered.signal_ts_ms + 78,
            registered.target_ts_ms + 78,
            &format!(
                "{}:{}",
                registered.primary.draft.zone_id.as_str(),
                registered.signal_ts_ms + 78
            ),
        );

        let result = acknowledged_restored_result(&settlement, &signal)
            .unwrap()
            .expect("legacy frozen state should find acknowledged settlement");

        assert_eq!(
            result.settlement_id.as_str(),
            format!("crowd_entry_forecast:{}", registered.contract_id.as_str())
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn observation_window_releases_at_target_without_waiting_for_evidence() {
        let mut state = ActiveCrowdContractState::default();
        let horizon = crate::crowd_entry::horizon::SignalHorizonV1::from_signal(1_623_456).unwrap();
        state.arm("contract-a".to_owned(), horizon).unwrap();

        assert!(!state.release_if_due(horizon.target_ts_ms - 1));
        assert!(state.current().is_some());
        assert!(state.release_if_due(horizon.target_ts_ms));
        assert!(state.current().is_none());
    }

    fn aggregate_trade(id: u64, ts_ms: i64, aggressive_buy: bool) -> AggTradeSnapshot {
        let ts = Utc.timestamp_millis_opt(ts_ms).single().unwrap();
        AggTradeSnapshot {
            aggregate_trade_id: Some(id),
            ts,
            price: 100_000.0 + id as f64,
            quantity: 1.0 + id as f64 / 100.0,
            aggressive_buy,
            exchange_event_time: Some(ts),
            transaction_time: Some(ts),
            local_received_at: ts,
        }
    }

    #[test]
    fn thirty_second_snapshot_history_with_external_volatility_reaches_monte_carlo_readiness() {
        let mut reservoir = TradeReservoir::default();
        let mut retained = None;
        for batch in 0_u64..4 {
            let batch_end_ms = 20_000 + batch as i64 * 10_000;
            let trades = (0_u64..6)
                .map(|offset| {
                    let id = batch * 6 + offset + 1;
                    aggregate_trade(
                        id,
                        batch_end_ms - 9_000 + offset as i64 * 1_500,
                        id % 2 == 0,
                    )
                })
                .collect::<Vec<_>>();
            retained = Some(accumulate_snapshot_trades(
                &mut reservoir,
                batch_end_ms,
                &trades,
            ));
        }
        let retained = retained.unwrap();
        let input = build_monte_carlo_input(
            MonteCarloInputObservationV1 {
                contract_id: "btc-10m:0:600000".to_owned(),
                observed_at_ms: 50_000,
                target_ts_ms: 600_000,
                window_open_price: 100_000.0,
                signal_price: 100_010.0,
                recent_trades: retained.trades,
                aggressive_buy_qty_10s: 12.0,
                aggressive_sell_qty_10s: 10.0,
                aggressive_buy_qty_60s: 60.0,
                aggressive_sell_qty_60s: 50.0,
                flow_windows: Vec::new(),
                price_change_60s_bps: Some(2.0),
                realized_volatility_60s_bps: Some(2.0),
                realized_volatility_180s_bps: None,
                realized_volatility_600s_bps: Some(6.0),
                visible_bid_depth_qty: 20.0,
                visible_ask_depth_qty: 18.0,
                bid_change_pct_30s: Some(1.0),
                ask_change_pct_30s: Some(-1.0),
                oi_change_pct: None,
                oi_is_stale: true,
            },
            20,
        )
        .unwrap();

        assert_eq!(input.recent_trades.len(), 24);
        assert_eq!(input.residual_returns_bps.len(), 7);
        assert!(input.blockers.is_empty());
    }

    #[test]
    fn monte_carlo_prefers_nearest_executable_depth_over_full_book_depth() {
        let selected = executable_depth_qty(2_500.0, Some(650_000.0), 65_000.0);

        assert_eq!(selected, 10.0);
    }

    #[test]
    fn execution_grade_pause_does_not_clear_accumulated_trades() {
        let mut reservoir = TradeReservoir::default();
        let first = (1_u64..=12)
            .map(|id| aggregate_trade(id, 10_000 + id as i64, id % 2 == 0))
            .collect::<Vec<_>>();
        let second = (13_u64..=24)
            .map(|id| aggregate_trade(id, 11_000 + id as i64, id % 2 == 0))
            .collect::<Vec<_>>();

        let paused = accumulate_snapshot_trades(&mut reservoir, 11_000, &first);
        assert_eq!(paused.diagnostics.retained_trade_count, 12);
        let resumed = accumulate_snapshot_trades(&mut reservoir, 12_000, &second);

        assert_eq!(resumed.diagnostics.retained_trade_count, 24);
        assert_eq!(resumed.diagnostics.aggressive_buy_count, 12);
        assert_eq!(resumed.diagnostics.aggressive_sell_count, 12);
    }

    #[test]
    fn fresh_orderbook_is_ready_when_quiet_trades_lower_composite_grade() {
        let ready = CrowdEntryMarketReadiness {
            composite_execution_grade: false,
            orderbook_status: OrderBookStatus::Ready,
            orderbook_summary_available: true,
            orderbook_age_ms: Some(100),
            depth_total_latency_ms: Some(120),
            snapshot_age_ms: 80,
            current_price: 100_000.0,
        };

        assert!(ready.is_ready(2_000, 5_000, 2_000));

        let rejected = [
            CrowdEntryMarketReadiness {
                composite_execution_grade: false,
                orderbook_status: OrderBookStatus::Stale,
                ..ready
            },
            CrowdEntryMarketReadiness {
                orderbook_summary_available: false,
                ..ready
            },
            CrowdEntryMarketReadiness {
                orderbook_age_ms: Some(5_001),
                ..ready
            },
            CrowdEntryMarketReadiness {
                depth_total_latency_ms: Some(2_001),
                ..ready
            },
            CrowdEntryMarketReadiness {
                snapshot_age_ms: 2_001,
                ..ready
            },
        ];
        assert!(
            rejected
                .into_iter()
                .all(|input| !input.is_ready(2_000, 5_000, 2_000))
        );
    }

    fn candidate(center: f64) -> ContractCandidate {
        let zone = ZoneBand::normalized(center, 5.0).unwrap();
        let zone_id = ZoneId::new(1_500_000, zone, ZoneSource::Round).unwrap();
        let probabilities = CrowdProbabilitiesV1::new(0.8, 0.1, 0.1).unwrap();
        ContractCandidate {
            draft: ForecastDraft {
                forecast_id: ForecastId::new(&zone_id, ForecastDirection::Long),
                zone_id,
                zone,
                sources: vec![ZoneSource::Round],
                direction: ForecastDirection::Long,
                crowd_probabilities: probabilities,
                signal_ts_ms: 1_500_000,
                window_start_ms: 1_500_000,
                target_ts_ms: 2_100_000,
                entry_price: 100_000.0,
            },
            eligibility: CandidateEligibilityV1 {
                blockers: Vec::new(),
                registration_eligible: true,
            },
            features: ZoneFeaturesV1 {
                observed_at_ms: 1_500_000,
                snapshot_age_ms: 100,
                max_snapshot_age_ms: 2_000,
                remaining_window_ms: 300_000,
                current_price: 100_000.0,
                zone_distance_bps: ((100_000.0 / zone.center) - 1.0) * 10_000.0,
                inside_zone: true,
                trade_flow_available: true,
                aggressive_buy_acceleration: Some(2.0),
                aggressive_sell_acceleration: Some(0.5),
                cvd_delta_60s: Some(20.0),
                price_change_60s_bps: Some(4.0),
                oi_change_pct: None,
                oi_age_ms: None,
                oi_is_stale: true,
                bid_change_pct_30s: Some(2.0),
                ask_change_pct_30s: Some(-8.0),
                depth_pressure: DepthPressure::BuyStrengthening,
            },
        }
    }

    #[test]
    fn probability_observation_uses_contract_signal_identity() {
        let primary = candidate(100_000.0);

        let (observation_id, observed_at_ms) =
            probability_observation_identity(&primary, 1_500_078);

        assert_eq!(observed_at_ms, primary.draft.signal_ts_ms);
        assert_eq!(
            observation_id,
            format!(
                "{}:{}",
                primary.draft.zone_id.as_str(),
                primary.draft.signal_ts_ms
            )
        );
    }

    #[test]
    fn tied_base_crowd_probabilities_skip_directional_path_simulation() {
        let primary = candidate(100_000.0);
        let estimate = MonteCarloEstimateV1::ready(
            7,
            20_000,
            100_000.0,
            100_000.0,
            0.40,
            0.40,
            0.20,
            0.50,
            0.50,
            0.48,
            0.52,
            MonteCarloParameterSnapshotV1::default(),
        )
        .unwrap();

        assert!(
            directional_probability_primary(&primary, &estimate)
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn monte_carlo_price_geometry_is_frozen_to_the_trigger_price() {
        let primary = candidate(100_000.0);

        let (legacy_window_open_field, signal_price) =
            signal_relative_price_geometry(99_000.0, &primary);

        assert_eq!(legacy_window_open_field, 100_000.0);
        assert_eq!(signal_price, 100_000.0);
        assert_eq!(
            primary.draft.target_ts_ms - primary.draft.signal_ts_ms,
            600_000
        );
    }

    #[test]
    fn oi_availability_only_emits_on_degrade_and_recovery_edges() {
        let mut unavailable = false;

        assert_eq!(
            observe_availability(&mut unavailable, true),
            AvailabilityTransition::Unchanged
        );
        assert_eq!(
            observe_availability(&mut unavailable, false),
            AvailabilityTransition::Degraded
        );
        assert_eq!(
            observe_availability(&mut unavailable, false),
            AvailabilityTransition::Unchanged
        );
        assert_eq!(
            observe_availability(&mut unavailable, true),
            AvailabilityTransition::Recovered
        );
        assert_eq!(
            observe_availability(&mut unavailable, true),
            AvailabilityTransition::Unchanged
        );
    }

    #[test]
    fn finite_stream_with_events_reconnects_silently() {
        let mut unavailable = false;

        assert_eq!(
            observe_stream_cycle(&mut unavailable, true),
            AvailabilityTransition::Unchanged
        );
        assert_eq!(
            observe_stream_cycle(&mut unavailable, true),
            AvailabilityTransition::Unchanged
        );
        assert_eq!(
            observe_stream_cycle(&mut unavailable, false),
            AvailabilityTransition::Degraded
        );
        assert_eq!(
            observe_stream_cycle(&mut unavailable, false),
            AvailabilityTransition::Unchanged
        );
        assert_eq!(
            observe_stream_cycle(&mut unavailable, true),
            AvailabilityTransition::Recovered
        );
    }

    #[test]
    fn snapshot_collects_all_zones_before_registering_one_contract() {
        let mut book = ContractBook::default();

        let updates = commit_candidate_snapshot(
            &mut book,
            vec![
                candidate(100_200.0),
                candidate(100_000.0),
                candidate(99_800.0),
            ],
        )
        .unwrap();

        assert!(matches!(
            updates.as_slice(),
            [ContractBookUpdate::Registered(_)]
        ));
        let ContractBookUpdate::Registered(registered) = &updates[0] else {
            unreachable!();
        };
        assert_eq!(registered.resonance.len(), 2);
        assert_eq!(book.registration_count(), 1);
    }

    #[test]
    fn frozen_primary_builds_path_context_from_the_complete_zone_snapshot() {
        let primary = candidate(100_000.0);
        let lower = candidate(99_800.0).draft.zone;
        let upper = candidate(100_200.0).draft.zone;

        let context = crowd_path_context(&primary, &[upper, lower]).unwrap();

        assert_eq!(context.primary_direction, ForecastDirection::Long);
        assert_eq!(context.entry_zone, primary.draft.zone);
        assert_eq!(context.adverse_liquidity_zone, lower);
    }

    #[test]
    fn joint_path_primary_direction_is_resolved_only_from_the_t0_flow_snapshot() {
        assert_eq!(
            joint_path_primary_direction_from_flow(Some(0.25), Some(1.0), Some(9.0), -8.0),
            Some(ForecastDirection::Long)
        );
        assert_eq!(
            joint_path_primary_direction_from_flow(None, Some(1.0), Some(9.0), 8.0),
            Some(ForecastDirection::Short)
        );
        assert_eq!(
            joint_path_primary_direction_from_flow(None, None, None, 0.0),
            None
        );
    }

    #[test]
    fn path_display_registration_uses_only_frozen_contract_geometry() {
        let primary = candidate(100_000.0);
        let entry = primary.draft.zone;
        let adverse = candidate(99_800.0).draft.zone;
        let mut book = ContractBook::default();
        let updates = book
            .observe_batch_with_monte_carlo(
                ContractCandidateBatch::new(vec![primary]).unwrap(),
                |_| {
                    let mut estimate = MonteCarloEstimateV1::ready(
                        7,
                        100,
                        99_900.0,
                        100_000.0,
                        0.8,
                        0.1,
                        0.1,
                        0.6,
                        0.4,
                        0.55,
                        0.65,
                        MonteCarloParameterSnapshotV1::default(),
                    )?;
                    let mut counts = CrowdPathCounts::default();
                    counts.record(CrowdPathOutcome::Follow, true, true, false);
                    estimate.crowd_path =
                        Some(counts.into_estimate(ForecastDirection::Long, entry, adverse)?);
                    Ok(estimate)
                },
            )
            .unwrap();
        let ContractBookUpdate::Registered(contract) = &updates[0] else {
            panic!("expected registered contract");
        };

        let registration = path_display_registration(contract).unwrap().unwrap();

        assert_eq!(registration.primary_direction, ForecastDirection::Long);
        assert_eq!(registration.entry_zone, entry);
        assert_eq!(registration.adverse_liquidity_zone, adverse);
        assert_eq!(registration.signal_price, 100_000.0);
    }

    fn restored_payload_with_path() -> CrowdEntryMonteCarloSettlementPayload {
        let mut estimate = MonteCarloEstimateV1::ready(
            7,
            100,
            100_000.0,
            100_000.0,
            0.8,
            0.1,
            0.1,
            0.6,
            0.4,
            0.55,
            0.65,
            MonteCarloParameterSnapshotV1::default(),
        )
        .unwrap();
        let mut counts = CrowdPathCounts::default();
        counts.record(CrowdPathOutcome::Follow, true, true, false);
        estimate.crowd_path = Some(
            counts
                .into_estimate(
                    ForecastDirection::Long,
                    ZoneBand::normalized(100_000.0, 5.0).unwrap(),
                    ZoneBand::normalized(99_800.0, 5.0).unwrap(),
                )
                .unwrap(),
        );
        CrowdEntryMonteCarloSettlementPayload {
            horizon_protocol: crate::crowd_entry::horizon::SIGNAL_RELATIVE_HORIZON_PROTOCOL
                .to_owned(),
            contract_id: "crowd-entry-signal-10m:v1:1500000:2100000".to_owned(),
            forecast_id: "crowd-entry-contract-v3:1500000:2100000".to_owned(),
            signal_ts_ms: 1_500_000,
            window_start_ms: 1_500_000,
            target_ts_ms: 2_100_000,
            window_open_price: 100_000.0,
            signal_price: 100_000.0,
            monte_carlo: estimate,
            final_probability: None,
        }
    }

    #[test]
    fn newest_unexpired_payload_selects_the_restored_signal() {
        let mut expired = restored_payload_with_path();
        expired.signal_ts_ms = 900_000;
        expired.window_start_ms = 900_000;
        expired.target_ts_ms = 1_500_000;
        expired.contract_id = "expired".to_owned();
        let mut newest = restored_payload_with_path();
        newest.signal_ts_ms = 1_600_000;
        newest.window_start_ms = 1_600_000;
        newest.target_ts_ms = 2_200_000;
        newest.contract_id = "newest".to_owned();
        let payloads = vec![newest, expired];

        let selected = select_newest_unexpired_payload(&payloads, 1_700_000)
            .expect("one payload is still pending");

        assert_eq!(selected.contract_id, "newest");
    }

    fn settlement_result_for_payload(
        payload: &CrowdEntryMonteCarloSettlementPayload,
    ) -> crate::crowd_entry::settlement::CrowdEntryMonteCarloSettlementResult {
        resolve_crowd_entry_monte_carlo_payload(
            payload,
            &SettlementEvidence {
                settlement_id: SettlementId::new(
                    SettlementLane::CrowdEntryForecast,
                    &payload.contract_id,
                )
                .unwrap(),
                aggregate_trade_id: 42,
                source: "binance_agg_trade".to_owned(),
                target_ts_ms: payload.target_ts_ms,
                actual_ts_ms: payload.target_ts_ms + 1,
                price: payload.signal_price + 10.0,
                lag_ms: 1,
                timely: true,
                aggressive_buy: Some(true),
                high_price: Some(payload.signal_price + 10.0),
                high_ts_ms: Some(payload.target_ts_ms + 1),
                low_price: Some(payload.signal_price),
                low_ts_ms: Some(payload.signal_ts_ms),
            },
        )
        .unwrap()
    }

    #[test]
    fn restored_pending_payload_arms_the_same_contract_once() {
        let payload = restored_payload_with_path();
        let mut displays = CrowdPathDisplayBook::default();
        let mut restored = HashMap::new();
        let mut active = ActiveCrowdContractState::default();

        assert_eq!(
            restore_pending_path_tracking(
                &mut active,
                &mut displays,
                &mut restored,
                vec![payload.clone()],
                1_600_000,
            )
            .unwrap(),
            1
        );
        assert_eq!(
            active.current(),
            Some(&ActiveCrowdContractV1 {
                contract_id: payload.contract_id.clone(),
                horizon: crate::crowd_entry::horizon::SignalHorizonV1 {
                    signal_ts_ms: payload.signal_ts_ms,
                    target_ts_ms: payload.target_ts_ms,
                },
            })
        );
        assert_eq!(
            restore_pending_path_tracking(
                &mut active,
                &mut displays,
                &mut restored,
                vec![payload.clone()],
                1_600_001,
            )
            .unwrap(),
            0
        );
        let mut simulation_calls = 0;
        if restored_path_contract(&restored, payload.window_start_ms).is_none() {
            simulation_calls += 1;
        }
        assert_eq!(simulation_calls, 0);
        assert_eq!(
            restored_path_contract(&restored, payload.window_start_ms),
            Some(payload.contract_id.as_str())
        );
        displays
            .observe(
                &payload.contract_id,
                PathDisplayObservationV1 {
                    observed_at_ms: 1_600_001,
                    price: 100_001.0,
                    recent_trades: Vec::new(),
                    aggressive_buy_qty_10s: None,
                    aggressive_sell_qty_10s: None,
                },
            )
            .unwrap();
    }

    #[test]
    fn due_payload_stays_in_settlement_queue_without_rearming_observation() {
        let payload = restored_payload_with_path();
        let mut displays = CrowdPathDisplayBook::default();
        let mut restored = HashMap::new();
        let mut active = ActiveCrowdContractState::default();

        let restored_count = restore_pending_path_tracking(
            &mut active,
            &mut displays,
            &mut restored,
            vec![payload.clone()],
            payload.target_ts_ms,
        )
        .unwrap();

        assert_eq!(restored_count, 0);
        assert!(active.current().is_none());
        assert!(restored.is_empty());
    }

    #[test]
    fn acknowledged_result_rearms_for_the_next_signal() {
        let mut state = ActiveCrowdContractState::default();
        let first = crate::crowd_entry::horizon::SignalHorizonV1::from_signal(1_623_456).unwrap();
        state.arm("contract-a".to_owned(), first).unwrap();

        assert!(state.release_if_terminal("contract-a", first.target_ts_ms));
        let next = state.horizon_for_signal(2_300_123).unwrap();
        assert_eq!(next.signal_ts_ms, 2_300_123);
        assert_eq!(next.target_ts_ms, 2_900_123);
        assert!(state.arm("contract-b".to_owned(), next).unwrap());
    }
}
