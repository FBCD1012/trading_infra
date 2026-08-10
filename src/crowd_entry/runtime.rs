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

impl RuntimeState {
    fn process_snapshot(
        &mut self,
        snapshot: LiquidityApiSnapshotV1,
        observed_at_ms: i64,
    ) -> anyhow::Result<()> {
        self.update_open_interest(&snapshot.snapshot.open_interest);
        let reservoir_snapshot = accumulate_snapshot_trades(
            &mut self.trade_reservoir,
            observed_at_ms,
            &snapshot.snapshot.recent_agg_trades,
        );
        let joint_path_frame = match self.joint_path_live_adapter.observe(
            &snapshot,
            &reservoir_snapshot,
            observed_at_ms,
            JointPathInputLimitsV1 {
                max_snapshot_age_ms: self.config.crowd_entry_forecast.max_snapshot_age_ms,
                max_orderbook_age_ms: self.config.liquidity.max_orderbook_age_ms,
                max_trade_age_ms: self.config.liquidity.max_signal_latency_ms,
                max_depth_behavior_age_ms: self.config.liquidity.max_signal_latency_ms,
            },
        )? {
            JointPathLiveFrameStatusV1::Ready(frame) => {
                self.joint_path_frame_recorder.append(&frame)?;
                Some(frame)
            }
            JointPathLiveFrameStatusV1::NotReady { .. }
            | JointPathLiveFrameStatusV1::DuplicateSlot => None,
        };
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
        let settlement_report = self.settlement.dispatch_due(observed_at_ms)?;
        for stored in settlement_report.acknowledged_results {
            if stored.result_version == DUAL_SHADOW_RESULT_VERSION {
                // The dual-shadow adapter has already delivered the versioned row.
                // It is research-only and must not mutate either production lifecycle.
                continue;
            }
            if stored.result_version == JOINT_PATH_RESULT_VERSION {
                let result: CrowdEntryJointPathSettlementResultV1 =
                    serde_json::from_value(stored.result_json)
                        .context("invalid acknowledged Crowd Entry joint-path result")?;
                self.joint_path_probability_controller
                    .acknowledge_settlement(&result.signal.signal_id)?;
                self.joint_path_runtime_state_store.save(None)?;
                println!("{}", format_joint_path_settlement_line(&result));
                continue;
            }
            let result: CrowdEntryMonteCarloSettlementResult =
                serde_json::from_value(stored.result_json)
                    .context("invalid acknowledged Crowd Entry Monte Carlo result")?;
            record_acknowledged_probability_settlement(
                &mut self.probability_controller,
                &mut self.probability_journals,
                &self.runtime_state_store,
                &result,
            )?;
            self.active_contract
                .release_if_terminal(&result.contract_id, result.target_ts_ms);
            let failure_review = self.record_probability_analysis(&result)?;
            println!("{}", format_monte_carlo_settlement_line(&result));
            if let Some(review) = failure_review {
                println!("{review}");
            }
        }
        let lifecycle_clock_ms = observed_at_ms.max(snapshot.generated_at.timestamp_millis());
        handoff_due_probability_signal(
            &mut self.probability_controller,
            &mut self.probability_journals,
            &self.runtime_state_store,
            lifecycle_clock_ms,
        )?;
        self.active_contract.release_if_due(lifecycle_clock_ms);

        let market_data_ready = CrowdEntryMarketReadiness::from_snapshot(&snapshot, observed_at_ms)
            .is_ready(
                self.config.liquidity.max_signal_latency_ms,
                self.config.liquidity.max_orderbook_age_ms,
                self.config.crowd_entry_forecast.max_snapshot_age_ms,
            );
        let signal_ts_ms = snapshot.generated_at.timestamp_millis();
        self.emit_monte_carlo_heartbeat(signal_ts_ms);
        let dual_shadow_v6 = joint_path_frame
            .as_ref()
            .map(|frame| self.evaluate_joint_path_frame(&snapshot, frame))
            .transpose()?
            .flatten();
        let dual_shadow_v5_reuse = if market_data_ready
            && self.dual_shadow_controller.is_some()
            && let (Some(frame), Some(v6)) = (joint_path_frame.as_ref(), dual_shadow_v6)
        {
            self.evaluate_dual_shadow_frame(
                &snapshot,
                frame,
                &reservoir_snapshot,
                observed_at_ms,
                v6,
            )?
        } else {
            None
        };
        if self.config.crowd_entry_forecast.joint_path_mode == CrowdEntryJointPathMode::Formal {
            // Formal v6 is fail-closed: regardless of whether this slot was ready,
            // the legacy v5 contract path is never used as an implicit fallback.
            return Ok(());
        }
        let horizon = self.active_contract.horizon_for_signal(signal_ts_ms)?;
        let contract_start_ms = horizon.signal_ts_ms;
        let target_ts_ms = horizon.target_ts_ms;
        if !market_data_ready {
            return Ok(());
        }
        if let Some(contract_id) =
            restored_path_contract(&self.restored_paths, contract_start_ms).map(str::to_owned)
        {
            self.observe_path_display(&contract_id, &snapshot)?;
            return Ok(());
        }
        if self.recorder.contains_window(contract_start_ms)
            && self.contracts.get(contract_start_ms).is_none()
        {
            return Ok(());
        }
        if !self
            .monte_carlo_evaluation_gate
            .should_run(signal_ts_ms, MONTE_CARLO_EVALUATION_INTERVAL_MS)
        {
            return Ok(());
        }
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
        let structural_zones = zones
            .iter()
            .map(|candidate| candidate.band)
            .collect::<Vec<_>>();
        let mut contract_candidates = Vec::with_capacity(zones.len());
        for candidate in zones {
            let features = extract_zone_features(
                &feature_input,
                &candidate.band,
                (self.config.crowd_entry_forecast.oi_stale_after_secs as i64).saturating_mul(1_000),
                self.config.crowd_entry_forecast.max_snapshot_age_ms,
            )?;
            let eligibility = CandidateEligibilityV1::from_features(&features);
            let source = candidate
                .sources
                .first()
                .copied()
                .context("candidate zone has no source")?;
            let zone_id = ZoneId::new(contract_start_ms, candidate.band, source)?;
            // Candidate zones are intentionally directionless until Monte Carlo
            // returns a valid probability distribution. This neutral value is
            // never persisted or displayed; ContractBook replaces it at the gate.
            let direction = ForecastDirection::Long;
            let draft = ForecastDraft {
                forecast_id: ForecastId::new(&zone_id, direction),
                zone_id,
                zone: candidate.band,
                sources: candidate.sources,
                direction,
                crowd_probabilities: CrowdProbabilitiesV1::new(1.0 / 3.0, 1.0 / 3.0, 1.0 / 3.0)?,
                signal_ts_ms,
                window_start_ms: contract_start_ms,
                target_ts_ms,
                entry_price: snapshot.snapshot.liquidity_map.current_price,
            };
            contract_candidates.push(ContractCandidate {
                draft,
                eligibility,
                features,
            });
        }
        let batch = ContractCandidateBatch::new(contract_candidates)?;
        let monte_carlo_config = MonteCarloSimulationConfig {
            path_count: self.config.crowd_entry_forecast.monte_carlo_paths,
            batch_count: self.config.crowd_entry_forecast.monte_carlo_batches,
            step_secs: self.config.crowd_entry_forecast.monte_carlo_step_secs,
            advice_threshold: self
                .config
                .crowd_entry_forecast
                .monte_carlo_advice_threshold,
        };
        let min_recent_trades = self
            .config
            .crowd_entry_forecast
            .monte_carlo_min_recent_trades;
        let mut frozen_input = None;
        let mut frozen_diagnostics: Option<TradeReservoirDiagnosticsV1> = None;
        let mut frozen_final_probability: Option<FinalProbabilityEstimateV1> = None;
        let calibration_model = self.calibration_model.as_ref();
        let eligible_settlement_count = calibration_samples(self.analysis_store.samples()).len();
        self.latest_probability = None;
        let latest_probability = &mut self.latest_probability;
        let probability_controller = &mut self.probability_controller;
        let probability_journals = &mut self.probability_journals;
        let runtime_state_store = &self.runtime_state_store;
        let updates = self
            .contracts
            .observe_batch_with_probability_gate(batch, |primary| {
                let (observation_id, probability_observed_at_ms) =
                    probability_observation_identity(primary, primary.features.observed_at_ms);
                let simulation_seed = probability_controller.simulation_seed(&observation_id);
                let reusable = dual_shadow_v5_reuse
                    .as_ref()
                    .filter(|cached| cached.observation_id == observation_id);
                let (input, base_estimate) = if let Some(cached) = reusable {
                    (cached.input.clone(), cached.estimate.clone())
                } else {
                    let observation = monte_carlo_observation(
                        &snapshot,
                        primary,
                        reservoir_snapshot.trades.clone(),
                    );
                    let input = build_monte_carlo_input(observation, min_recent_trades)?;
                    let estimate =
                        simulate_order_flow_with_seed(&input, monte_carlo_config, simulation_seed)?;
                    (input, estimate)
                };
                if base_estimate.readiness
                    == crate::crowd_entry::monte_carlo::MonteCarloReadiness::NotReady
                {
                    return Ok(None);
                }
                let final_probability = reusable
                    .and_then(|cached| cached.final_probability.clone())
                    .map(Ok)
                    .unwrap_or_else(|| {
                        apply_probability_calibration(
                            base_estimate
                                .p_up
                                .context("ready Monte Carlo estimate is missing UP probability")?,
                            calibration_model,
                            eligible_settlement_count,
                        )
                    })?;
                *latest_probability = Some(final_probability.clone());
                let Some(probability_primary) =
                    directional_probability_primary(primary, &base_estimate)?
                else {
                    return Ok(None);
                };
                let path_context = crowd_path_context(&probability_primary, &structural_zones)?;
                let estimate = simulate_order_flow_with_path_seed(
                    &input,
                    monte_carlo_config,
                    &path_context,
                    simulation_seed,
                )?;
                let runtime_update = probability_controller.observe(ProbabilityRuntimeInputV1 {
                    observation_id,
                    observed_at_ms: probability_observed_at_ms,
                    entry_price: primary.draft.entry_price,
                    estimate: estimate.clone(),
                    monte_carlo_input: input.clone(),
                    path_context,
                    market_transmission: probability_market_transmission(
                        &probability_primary,
                        &estimate,
                    ),
                    structure_valid: probability_primary.features.inside_zone,
                    raw_opposite_evidence: raw_opposite_evidence(
                        probability_controller,
                        &probability_primary,
                    ),
                })?;
                record_probability_runtime_update(
                    probability_journals,
                    runtime_state_store,
                    probability_controller.lifecycle().state(),
                    &runtime_update,
                )?;
                let formal_direction = runtime_update_released_formal_signal(&runtime_update)
                    .map(|signal| signal.crowd_direction);
                let formal_released = formal_direction.is_some();
                let path_event = matches!(
                    &runtime_update,
                    RuntimeProbabilityUpdate::Lifecycle(LifecycleUpdate::PathEvent(_))
                        | RuntimeProbabilityUpdate::PairedReview {
                            lifecycle: LifecycleUpdate::PathEvent(_),
                            ..
                        }
                );
                if formal_released {
                    frozen_input = Some(input);
                    frozen_diagnostics = Some(reservoir_snapshot.diagnostics.clone());
                    frozen_final_probability = Some(final_probability);
                }
                Ok(
                    (formal_released || path_event).then_some(ProbabilityRegistrationV1 {
                        estimate,
                        formal_direction,
                    }),
                )
            })?;
        for update in updates {
            match update {
                ContractBookUpdate::Registered(registered) => {
                    let final_probability = frozen_final_probability
                        .as_ref()
                        .context("registered contract is missing frozen final probability")?;
                    self.frozen_probability = Some(final_probability.clone());
                    self.settlement.register_with_probability(
                        &registered,
                        final_probability,
                        observed_at_ms,
                        self.config.crowd_entry_forecast.max_settlement_lag_ms,
                    )?;
                    self.active_contract.arm(
                        registered.contract_id.as_str().to_owned(),
                        SignalHorizonV1 {
                            signal_ts_ms: registered.signal_ts_ms,
                            target_ts_ms: registered.target_ts_ms,
                        },
                    )?;
                    let row = ContractForecastCsvRow::from_registered(&registered)?;
                    let is_new = self.recorder.append(&row)?;
                    let estimate = registered
                        .monte_carlo
                        .as_ref()
                        .context("registered contract is missing frozen Monte Carlo output")?;
                    let input = frozen_input
                        .as_ref()
                        .context("registered contract is missing frozen Monte Carlo input")?;
                    let diagnostics = frozen_diagnostics.as_ref().context(
                        "registered contract is missing frozen trade reservoir diagnostics",
                    )?;
                    self.input_audit_recorder
                        .append(&MonteCarloInputAuditCsvRow::new(
                            registered.contract_id.as_str(),
                            registered.forecast_id.as_str(),
                            registered.signal_ts_ms,
                            registered.window_start_ms,
                            registered.target_ts_ms,
                            input,
                            diagnostics,
                            !registered.primary.features.oi_is_stale
                                && registered.primary.features.oi_change_pct.is_some(),
                        )?)?;
                    self.monte_carlo_recorder
                        .append(&MonteCarloProbabilityCsvRow::new(
                            registered.contract_id.as_str(),
                            registered.forecast_id.as_str(),
                            registered.signal_ts_ms,
                            registered.window_start_ms,
                            registered.target_ts_ms,
                            estimate,
                        )?)?;
                    self.crowd_path_probability_recorder.append(
                        &CrowdPathProbabilityCsvRow::new(
                            registered.contract_id.as_str(),
                            registered.forecast_id.as_str(),
                            registered.signal_ts_ms,
                            registered.window_start_ms,
                            registered.target_ts_ms,
                            estimate,
                        )?,
                    )?;
                    self.path_recorder.append(&PathCsvRow::from_candidate(
                        &registered,
                        &registered.primary,
                        PathRole::Primary,
                    )?)?;
                    for candidate in &registered.resonance {
                        self.path_recorder.append(&PathCsvRow::from_candidate(
                            &registered,
                            candidate,
                            PathRole::Resonance,
                        )?)?;
                    }
                    for candidate in &registered.initial_conflicts {
                        self.path_recorder.append(&PathCsvRow::from_candidate(
                            &registered,
                            candidate,
                            PathRole::Conflict,
                        )?)?;
                    }
                    if is_new {
                        println!(
                            "{}",
                            format_contract_card_with_input(
                                &self.config.futures_pair,
                                &registered,
                                observed_at_ms,
                                self.config
                                    .crowd_entry_forecast
                                    .monte_carlo_advice_threshold,
                                Some(diagnostics),
                            )
                        );
                    }
                }
                ContractBookUpdate::PathResonance { candidate, .. } => {
                    let registered = self
                        .contracts
                        .get(candidate.draft.window_start_ms)
                        .context("contract disappeared during resonance update")?
                        .clone();
                    self.path_recorder.append(&PathCsvRow::from_candidate(
                        &registered,
                        &candidate,
                        PathRole::Resonance,
                    )?)?;
                }
                ContractBookUpdate::PathConflict { candidate, .. } => {
                    let registered = self
                        .contracts
                        .get(candidate.draft.window_start_ms)
                        .context("contract disappeared during conflict update")?
                        .clone();
                    self.path_recorder.append(&PathCsvRow::from_candidate(
                        &registered,
                        &candidate,
                        PathRole::Conflict,
                    )?)?;
                }
            }
        }
        if let Some(contract) = self.contracts.get(contract_start_ms)
            && let Some(registration) = path_display_registration(contract)?
        {
            self.path_display.register(registration)?;
            let contract_id = contract.contract_id.as_str().to_owned();
            self.observe_path_display(&contract_id, &snapshot)?;
        }
        Ok(())
    }

    fn evaluate_joint_path_frame(
        &mut self,
        snapshot: &LiquidityApiSnapshotV1,
        frame: &crate::crowd_entry::joint_path::JointMarketFrameV1,
    ) -> anyhow::Result<Option<DualShadowRuntimeModelInputV1>> {
        self.joint_path_probability_controller
            .release_pending_tie_if_due(frame.end_ts_ms);
        if self
            .joint_path_probability_controller
            .formal_evaluation_complete()
        {
            return Ok(None);
        }
        let Some(artifact) = self.joint_path_probability_controller.artifact().cloned() else {
            return Ok(self.dual_shadow_controller.as_ref().map(|_| {
                DualShadowRuntimeModelInputV1::not_ready(
                    ShadowModelKindV1::V6,
                    vec!["joint-path artifact is unavailable".to_owned()],
                    None,
                    None,
                    0,
                )
            }));
        };
        let candidate_id = format!(
            "{}:{}:{}",
            frame.sequence_id, frame.frame_index, frame.end_ts_ms
        );
        let seed = joint_path_runtime_seed(
            &artifact.protocol_version,
            &artifact.artifact_id,
            &candidate_id,
            frame.end_ts_ms,
        );
        let path_context = joint_path_context_from_t0(
            snapshot,
            frame,
            self.config.crowd_entry_forecast.zone_half_width_bps,
        )?;
        let estimate = simulate_joint_paths_with_path_context(
            &artifact,
            frame,
            JointPathSimulationConfig {
                paths: self.config.crowd_entry_forecast.monte_carlo_paths,
                ..JointPathSimulationConfig::default()
            },
            seed,
            path_context,
        )?;
        let update = self
            .joint_path_probability_controller
            .observe(JointPathRuntimeInputV1 {
                candidate_id: candidate_id.clone(),
                observed_at_ms: frame.end_ts_ms,
                entry_price: frame.mid_price,
                estimate,
                input_fresh: true,
                frame_valid: true,
                // These values document that v6 release does not consult the
                // legacy confirmation gates. They are intentionally pessimistic.
                legacy_gates: JointPathLegacyGateSnapshotV1 {
                    market_transmission: false,
                    probability_gap: 0.0,
                    conservative_probability: 0.0,
                    batch_direction_agreement: 0.0,
                },
            })?;
        let dual_evaluation = self.dual_shadow_controller.as_ref().map(|_| match &update {
            JointPathRuntimeUpdateV1::Shadow(snapshot)
            | JointPathRuntimeUpdateV1::PendingTie(snapshot) => {
                DualShadowRuntimeModelInputV1::ready(
                    ShadowModelKindV1::V6,
                    snapshot.raw_p_up,
                    snapshot.calibrated_p_up,
                    Some(snapshot.artifact_id.clone()),
                    Some(artifact.calibration.state),
                    snapshot.evaluation_latency_ms,
                )
            }
            JointPathRuntimeUpdateV1::NotReady(blockers) => {
                DualShadowRuntimeModelInputV1::not_ready(
                    ShadowModelKindV1::V6,
                    blockers.clone(),
                    Some(artifact.artifact_id.clone()),
                    Some(artifact.calibration.state),
                    0,
                )
            }
            JointPathRuntimeUpdateV1::Off => DualShadowRuntimeModelInputV1::not_ready(
                ShadowModelKindV1::V6,
                vec!["joint-path runtime is off".to_owned()],
                Some(artifact.artifact_id.clone()),
                Some(artifact.calibration.state),
                0,
            ),
            JointPathRuntimeUpdateV1::FormalFrozen(_)
            | JointPathRuntimeUpdateV1::AlreadyFrozen(_) => {
                DualShadowRuntimeModelInputV1::not_ready(
                    ShadowModelKindV1::V6,
                    vec!["joint-path runtime is not in shadow evaluation state".to_owned()],
                    Some(artifact.artifact_id.clone()),
                    Some(artifact.calibration.state),
                    0,
                )
            }
        });
        match update {
            JointPathRuntimeUpdateV1::Shadow(snapshot) => {
                self.joint_path_recorder.append_snapshot(
                    &artifact.protocol_version,
                    &candidate_id,
                    frame.end_ts_ms,
                    frame.mid_price,
                    artifact.calibration.state,
                    "shadow",
                    &snapshot,
                )?;
            }
            JointPathRuntimeUpdateV1::PendingTie(snapshot) => {
                self.joint_path_recorder.append_snapshot(
                    &artifact.protocol_version,
                    &candidate_id,
                    frame.end_ts_ms,
                    frame.mid_price,
                    artifact.calibration.state,
                    "pending_tie",
                    &snapshot,
                )?;
            }
            JointPathRuntimeUpdateV1::FormalFrozen(signal) => {
                self.settlement.register_joint_path(
                    &signal,
                    frame.end_ts_ms,
                    self.config.crowd_entry_forecast.max_settlement_lag_ms,
                )?;
                let is_new = self.joint_path_recorder.append_frozen(&signal)?;
                self.joint_path_runtime_state_store.save(Some(&signal))?;
                if is_new {
                    println!(
                        "{}",
                        format_joint_path_freeze_card(&self.config.futures_pair, &signal)
                    );
                }
            }
            JointPathRuntimeUpdateV1::Off
            | JointPathRuntimeUpdateV1::NotReady(_)
            | JointPathRuntimeUpdateV1::AlreadyFrozen(_) => {}
        }
        Ok(dual_evaluation)
    }

    fn evaluate_dual_shadow_frame(
        &mut self,
        snapshot: &LiquidityApiSnapshotV1,
        frame: &crate::crowd_entry::joint_path::JointMarketFrameV1,
        reservoir: &TradeReservoirSnapshotV1,
        observed_at_ms: i64,
        v6: DualShadowRuntimeModelInputV1,
    ) -> anyhow::Result<Option<DualShadowV5ReuseV1>> {
        let zones = plan_zones(
            snapshot,
            self.config.crowd_entry_forecast.zone_half_width_bps,
        )?;
        let Some(zone) = zones.iter().min_by(|left, right| {
            (left.band.center - frame.mid_price)
                .abs()
                .total_cmp(&(right.band.center - frame.mid_price).abs())
        }) else {
            return Ok(None);
        };
        let target_ts_ms = frame
            .end_ts_ms
            .checked_add(600_000)
            .context("dual-shadow target timestamp overflow")?;
        let feature_input = feature_observations(
            snapshot,
            observed_at_ms,
            target_ts_ms,
            self.previous_oi,
            self.latest_oi,
        );
        let features = extract_zone_features(
            &feature_input,
            &zone.band,
            (self.config.crowd_entry_forecast.oi_stale_after_secs as i64).saturating_mul(1_000),
            self.config.crowd_entry_forecast.max_snapshot_age_ms,
        )?;
        let source = zone
            .sources
            .first()
            .copied()
            .context("dual-shadow structural zone has no source")?;
        let zone_id = ZoneId::new(frame.end_ts_ms, zone.band, source)?;
        let primary = ContractCandidate {
            draft: ForecastDraft {
                forecast_id: ForecastId::new(&zone_id, ForecastDirection::Long),
                zone_id,
                zone: zone.band,
                sources: zone.sources.clone(),
                direction: ForecastDirection::Long,
                crowd_probabilities: CrowdProbabilitiesV1::new(1.0 / 3.0, 1.0 / 3.0, 1.0 / 3.0)?,
                signal_ts_ms: frame.end_ts_ms,
                window_start_ms: frame.end_ts_ms,
                target_ts_ms,
                entry_price: frame.mid_price,
            },
            eligibility: CandidateEligibilityV1::from_features(&features),
            features,
        };
        let input = build_monte_carlo_input(
            monte_carlo_observation(snapshot, &primary, reservoir.trades.clone()),
            self.config
                .crowd_entry_forecast
                .monte_carlo_min_recent_trades,
        )?;
        let (observation_id, _) = probability_observation_identity(&primary, frame.end_ts_ms);
        let seed = self.probability_controller.simulation_seed(&observation_id);
        let started = Instant::now();
        let estimate = simulate_order_flow_with_seed(
            &input,
            MonteCarloSimulationConfig {
                path_count: self.config.crowd_entry_forecast.monte_carlo_paths,
                batch_count: self.config.crowd_entry_forecast.monte_carlo_batches,
                step_secs: self.config.crowd_entry_forecast.monte_carlo_step_secs,
                advice_threshold: self
                    .config
                    .crowd_entry_forecast
                    .monte_carlo_advice_threshold,
            },
            seed,
        )?;
        let evaluation_latency_ms =
            u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
        let mut reusable_final_probability = None;
        let v5 =
            if estimate.readiness == crate::crowd_entry::monte_carlo::MonteCarloReadiness::Ready {
                let raw_p_up = estimate
                    .p_up
                    .context("ready dual-shadow v5 estimate is missing UP probability")?;
                let final_probability = apply_probability_calibration(
                    raw_p_up,
                    self.calibration_model.as_ref(),
                    calibration_samples(self.analysis_store.samples()).len(),
                )?;
                reusable_final_probability = Some(final_probability.clone());
                DualShadowRuntimeModelInputV1::ready(
                    ShadowModelKindV1::V5,
                    raw_p_up,
                    Some(final_probability.final_up),
                    Some(
                        final_probability
                            .calibration_version
                            .clone()
                            .unwrap_or_else(|| final_probability.simulation_version.clone()),
                    ),
                    None,
                    evaluation_latency_ms,
                )
            } else {
                DualShadowRuntimeModelInputV1::not_ready(
                    ShadowModelKindV1::V5,
                    estimate.blockers.clone(),
                    Some(estimate.version.clone()),
                    None,
                    evaluation_latency_ms,
                )
            };
        let ttl_ms = i64::try_from(
            self.config
                .crowd_entry_forecast
                .dual_shadow_opportunity_ttl_secs,
        )
        .unwrap_or(i64::MAX)
        .saturating_mul(1_000);
        let controller = self
            .dual_shadow_controller
            .as_ref()
            .context("dual-shadow controller disappeared")?;
        let episode_id = controller
            .state()
            .opportunity
            .as_ref()
            .filter(|opportunity| {
                opportunity.status == DualShadowOpportunityStatusV1::Active
                    && frame.end_ts_ms < opportunity.expires_at_ms
            })
            .map(|opportunity| opportunity.episode_id.clone())
            .unwrap_or_else(|| format!("{}:{}", frame.sequence_id, frame.end_ts_ms));
        let runtime_frame = DualShadowRuntimeFrameV1 {
            candidate: DualShadowCandidateV1 {
                episode_id,
                symbol: self.config.futures_pair.clone(),
                observed_at_ms: frame.end_ts_ms,
                expires_at_ms: frame.end_ts_ms.saturating_add(ttl_ms),
                trigger_price: frame.mid_price,
            },
            v5,
            v6,
            session: dual_shadow_session(frame.end_ts_ms).to_owned(),
            volatility_bucket: dual_shadow_volatility_bucket(frame.realized_volatility).to_owned(),
            data_quality: frame.data_quality,
            depth_behavior: snapshot.snapshot.depth_behavior.clone(),
        };
        let update = self
            .dual_shadow_controller
            .as_mut()
            .context("dual-shadow controller disappeared")?
            .observe(runtime_frame)?;
        let state = self
            .dual_shadow_controller
            .as_ref()
            .context("dual-shadow controller disappeared")?
            .state();
        self.dual_shadow_runtime_state_store
            .as_ref()
            .context("dual-shadow state store disappeared")?
            .save(state)?;
        let recorder = self
            .dual_shadow_recorder
            .as_mut()
            .context("dual-shadow recorder disappeared")?;
        for evaluation in &update.evaluations {
            recorder.append_evaluation(evaluation)?;
        }
        for freeze in &update.state_update.new_model_freezes {
            recorder.append_first_ready(freeze)?;
            self.settlement.register_dual_shadow_first_ready(
                freeze,
                observed_at_ms,
                self.config.crowd_entry_forecast.max_settlement_lag_ms,
            )?;
        }
        if let Some(comparison) = update.state_update.new_comparison.as_ref() {
            recorder.append_comparison(comparison)?;
            self.settlement.register_dual_shadow_comparison(
                comparison,
                observed_at_ms,
                self.config.crowd_entry_forecast.max_settlement_lag_ms,
            )?;
        }
        Ok(Some(DualShadowV5ReuseV1 {
            observation_id,
            input,
            estimate,
            final_probability: reusable_final_probability,
        }))
    }

    fn emit_monte_carlo_heartbeat(&mut self, observed_at_ms: i64) {
        if self
            .heartbeat_log_gate
            .should_run(observed_at_ms, MONTE_CARLO_HEARTBEAT_INTERVAL_MS)
        {
            println!(
                "{}",
                format_runtime_probability_heartbeat_line(
                    self.probability_controller.lifecycle().state(),
                    self.latest_probability.as_ref(),
                    self.frozen_probability.as_ref(),
                )
            );
        }
    }

    fn record_probability_analysis(
        &mut self,
        result: &CrowdEntryMonteCarloSettlementResult,
    ) -> anyhow::Result<Option<String>> {
        let previous_target = self
            .analysis_store
            .samples()
            .iter()
            .filter(|sample| sample.target_ts_ms < result.target_ts_ms)
            .map(|sample| sample.target_ts_ms)
            .max();
        let Some(sample) = probability_analysis_sample(result, previous_target) else {
            return Ok(None);
        };
        if !self.analysis_store.append(sample.clone())? {
            return Ok(None);
        }
        let samples = calibration_samples(self.analysis_store.samples());
        if samples.len() >= 50
            && samples.len() % 10 == 0
            && let Some(model) = fit_probability_calibration(&samples)?
        {
            persist_probability_calibration_model(&self.calibration_model_path, &model)?;
            self.calibration_model = Some(model);
        }
        Ok(format_failure_review(&sample, self.analysis_store.report()))
    }

    fn observe_path_display(
        &mut self,
        contract_id: &str,
        snapshot: &LiquidityApiSnapshotV1,
    ) -> anyhow::Result<()> {
        let observation = path_display_observation(snapshot);
        let _ = self.path_display.observe(contract_id, observation)?;
        Ok(())
    }
}

fn monte_carlo_heartbeat_display(state: &LifecycleStateV1) -> MonteCarloHeartbeatDisplayV1 {
    let (probabilities, status) = match state {
        LifecycleStateV1::Candidate(candidate) => (
            Some(&candidate.latest),
            MonteCarloHeartbeatStatusV1::Observing,
        ),
        LifecycleStateV1::ConflictReview(review) => (
            Some(&review.candidate.latest),
            MonteCarloHeartbeatStatusV1::Observing,
        ),
        LifecycleStateV1::DataHold(held) => (
            Some(&held.candidate.latest),
            MonteCarloHeartbeatStatusV1::Observing,
        ),
        LifecycleStateV1::FormalFrozen(signal) => (
            Some(&signal.probabilities),
            MonteCarloHeartbeatStatusV1::FrozenAwaitingSettlement,
        ),
        LifecycleStateV1::Idle | LifecycleStateV1::Cancelled(_) | LifecycleStateV1::Settled(_) => {
            (None, MonteCarloHeartbeatStatusV1::WarmingUp)
        }
    };
    MonteCarloHeartbeatDisplayV1 {
        p_up: probabilities.map(|value| value.p_up),
        p_down: probabilities.map(|value| value.p_down),
        status,
    }
}

fn heartbeat_probability<'a>(
    state: &LifecycleStateV1,
    latest_probability: Option<&'a FinalProbabilityEstimateV1>,
    frozen_probability: Option<&'a FinalProbabilityEstimateV1>,
) -> Option<&'a FinalProbabilityEstimateV1> {
    match state {
        LifecycleStateV1::FormalFrozen(_) => frozen_probability,
        LifecycleStateV1::Idle
        | LifecycleStateV1::Candidate(_)
        | LifecycleStateV1::ConflictReview(_)
        | LifecycleStateV1::DataHold(_)
        | LifecycleStateV1::Cancelled(_)
        | LifecycleStateV1::Settled(_) => latest_probability,
    }
}

fn format_runtime_probability_heartbeat_line(
    state: &LifecycleStateV1,
    latest_probability: Option<&FinalProbabilityEstimateV1>,
    frozen_probability: Option<&FinalProbabilityEstimateV1>,
) -> String {
    let lifecycle = monte_carlo_heartbeat_display(state);
    format_final_probability_heartbeat_line(
        heartbeat_probability(state, latest_probability, frozen_probability),
        lifecycle.status,
    )
}

fn select_newest_unexpired_payload(
    payloads: &[CrowdEntryMonteCarloSettlementPayload],
    now_ms: i64,
) -> Option<&CrowdEntryMonteCarloSettlementPayload> {
    payloads
        .iter()
        .filter(|payload| payload.target_ts_ms > now_ms)
        .max_by_key(|payload| payload.signal_ts_ms)
}

fn restore_pending_path_tracking(
    active_contract: &mut ActiveCrowdContractState,
    path_display: &mut CrowdPathDisplayBook,
    restored_paths: &mut HashMap<i64, String>,
    pending_payloads: Vec<crate::crowd_entry::settlement::CrowdEntryMonteCarloSettlementPayload>,
    now_ms: i64,
) -> anyhow::Result<usize> {
    let mut restored_count = 0;
    for payload in pending_payloads {
        validate_signal_relative_payload(&payload)?;
        if now_ms >= payload.target_ts_ms {
            continue;
        }
        ensure!(
            restored_paths
                .get(&payload.window_start_ms)
                .is_none_or(|existing| existing == &payload.contract_id),
            "multiple restored Crowd Entry contracts share one window"
        );
        let horizon = SignalHorizonV1 {
            signal_ts_ms: payload.signal_ts_ms,
            target_ts_ms: payload.target_ts_ms,
        };
        if let Some(path) = payload.monte_carlo.crowd_path.as_ref() {
            path.validate()?;
        }
        let armed = active_contract.arm(payload.contract_id.clone(), horizon)?;
        if let Some(path) = payload.monte_carlo.crowd_path.as_ref() {
            path_display.register(PathDisplayRegistrationV1 {
                contract_id: payload.contract_id.clone(),
                primary_direction: path.primary_direction,
                entry_zone: path.entry_zone,
                adverse_liquidity_zone: path.adverse_liquidity_zone,
                registered_at_ms: payload.signal_ts_ms,
                signal_price: payload.signal_price,
            })?;
        }
        if armed {
            restored_count += 1;
        }
        restored_paths.insert(payload.window_start_ms, payload.contract_id);
    }
    Ok(restored_count)
}

fn restored_path_contract(
    restored_paths: &HashMap<i64, String>,
    window_start_ms: i64,
) -> Option<&str> {
    restored_paths.get(&window_start_ms).map(String::as_str)
}

fn crowd_path_context(
    primary: &ContractCandidate,
    structural_zones: &[ZoneBand],
) -> anyhow::Result<CrowdPathContextV1> {
    CrowdPathContextV1::from_structural_zones(
        primary.draft.direction,
        primary.draft.zone,
        structural_zones,
    )
}

fn joint_path_context_from_t0(
    snapshot: &LiquidityApiSnapshotV1,
    frame: &crate::crowd_entry::joint_path::JointMarketFrameV1,
    zone_half_width_bps: f64,
) -> anyhow::Result<Option<CrowdPathContextV1>> {
    let Some(primary_direction) = joint_path_primary_direction(frame) else {
        return Ok(None);
    };
    let zones = plan_zones(snapshot, zone_half_width_bps)?;
    let Some(entry_zone) = zones
        .iter()
        .min_by(|left, right| {
            (left.band.center - frame.mid_price)
                .abs()
                .total_cmp(&(right.band.center - frame.mid_price).abs())
        })
        .map(|zone| zone.band)
    else {
        return Ok(None);
    };
    let structural_zones = zones.iter().map(|zone| zone.band).collect::<Vec<_>>();
    CrowdPathContextV1::from_structural_zones(primary_direction, entry_zone, &structural_zones)
        .map(Some)
}

fn joint_path_primary_direction(
    frame: &crate::crowd_entry::joint_path::JointMarketFrameV1,
) -> Option<ForecastDirection> {
    joint_path_primary_direction_from_flow(
        frame.flow_imbalance,
        frame.aggressive_buy_qty,
        frame.aggressive_sell_qty,
        frame.cvd_60s,
    )
}

fn joint_path_primary_direction_from_flow(
    flow_imbalance: Option<f64>,
    aggressive_buy_qty: Option<f64>,
    aggressive_sell_qty: Option<f64>,
    cvd_60s: f64,
) -> Option<ForecastDirection> {
    let signed_flow = flow_imbalance
        .filter(|value| value.abs() > 1e-12)
        .or_else(|| {
            aggressive_buy_qty
                .zip(aggressive_sell_qty)
                .map(|(buy, sell)| buy - sell)
                .filter(|value| value.abs() > 1e-12)
        })
        .or_else(|| (cvd_60s.abs() > 1e-12).then_some(cvd_60s))?;
    Some(if signed_flow > 0.0 {
        ForecastDirection::Long
    } else {
        ForecastDirection::Short
    })
}

fn path_display_registration(
    contract: &crate::crowd_entry::contract::RegisteredContract,
) -> anyhow::Result<Option<PathDisplayRegistrationV1>> {
    let Some(path) = contract
        .monte_carlo
        .as_ref()
        .and_then(|estimate| estimate.crowd_path.as_ref())
    else {
        return Ok(None);
    };
    path.validate()?;
    Ok(Some(PathDisplayRegistrationV1 {
        contract_id: contract.contract_id.as_str().to_owned(),
        primary_direction: path.primary_direction,
        entry_zone: path.entry_zone,
        adverse_liquidity_zone: path.adverse_liquidity_zone,
        registered_at_ms: contract.signal_ts_ms,
        signal_price: contract.entry_price,
    }))
}

fn path_display_observation(snapshot: &LiquidityApiSnapshotV1) -> PathDisplayObservationV1 {
    let monitor = snapshot.snapshot.monitor.as_ref().or(snapshot
        .snapshot
        .liquidity_map
        .monitor
        .as_ref());
    let flow = monitor.and_then(|monitor| monitor.trade_flow.as_ref());
    let buy_qty_10s = flow
        .map(|flow| flow.window_10s.aggressive_buy_qty)
        .filter(|qty| qty.is_finite() && *qty >= 0.0);
    let sell_qty_10s = flow
        .map(|flow| flow.window_10s.aggressive_sell_qty)
        .filter(|qty| qty.is_finite() && *qty >= 0.0);
    PathDisplayObservationV1 {
        observed_at_ms: snapshot.generated_at.timestamp_millis(),
        price: snapshot.snapshot.liquidity_map.current_price,
        recent_trades: snapshot
            .snapshot
            .recent_agg_trades
            .iter()
            .filter_map(|trade| {
                Some(MonteCarloTradeV1 {
                    aggregate_trade_id: trade.aggregate_trade_id?,
                    ts_ms: trade.ts.timestamp_millis(),
                    price: trade.price,
                    quantity: trade.quantity,
                    aggressive_buy: trade.aggressive_buy,
                })
            })
            .collect(),
        aggressive_buy_qty_10s: buy_qty_10s,
        aggressive_sell_qty_10s: sell_qty_10s,
    }
}

fn monte_carlo_observation(
    snapshot: &LiquidityApiSnapshotV1,
    primary: &ContractCandidate,
    recent_trades: Vec<MonteCarloTradeV1>,
) -> MonteCarloInputObservationV1 {
    let map = &snapshot.snapshot.liquidity_map;
    let monitor = snapshot.snapshot.monitor.as_ref().or(map.monitor.as_ref());
    let flow = monitor.and_then(|monitor| monitor.trade_flow.as_ref());
    let nearest_depth = monitor.and_then(|monitor| {
        monitor
            .depth_bands
            .iter()
            .min_by(|left, right| left.band_bps.total_cmp(&right.band_bps))
    });
    let summary = map.orderbook_summary.as_ref();
    let price = map.current_price;
    let (window_open_price, signal_price) =
        signal_relative_price_geometry(map.window_open, primary);
    MonteCarloInputObservationV1 {
        contract_id: format!(
            "crowd-entry-signal-10m:v1:{}:{}",
            primary.draft.window_start_ms, primary.draft.target_ts_ms
        ),
        observed_at_ms: probability_observation_identity(primary, primary.features.observed_at_ms)
            .1,
        target_ts_ms: primary.draft.target_ts_ms,
        window_open_price,
        signal_price,
        recent_trades,
        aggressive_buy_qty_10s: flow.map_or(0.0, |flow| flow.window_10s.aggressive_buy_qty),
        aggressive_sell_qty_10s: flow.map_or(0.0, |flow| flow.window_10s.aggressive_sell_qty),
        aggressive_buy_qty_60s: flow.map_or(0.0, |flow| flow.window_60s.aggressive_buy_qty),
        aggressive_sell_qty_60s: flow.map_or(0.0, |flow| flow.window_60s.aggressive_sell_qty),
        flow_windows: flow.map_or_else(Vec::new, |flow| {
            flow.flow_windows
                .iter()
                .map(|window| {
                    MonteCarloFlowWindowV1::new(window.window_secs, window.buy_qty, window.sell_qty)
                })
                .collect()
        }),
        price_change_60s_bps: flow.and_then(|flow| flow.price_change_60s_bps),
        realized_volatility_60s_bps: flow.and_then(|flow| flow.realized_volatility_60s_bps),
        realized_volatility_180s_bps: flow.and_then(|flow| flow.realized_volatility_180s_bps),
        realized_volatility_600s_bps: flow.and_then(|flow| flow.realized_volatility_600s_bps),
        visible_bid_depth_qty: executable_depth_qty(
            summary.map_or(0.0, |summary| summary.visible_bid_quantity),
            nearest_depth.map(|depth| depth.bid_notional_usdt),
            price,
        ),
        visible_ask_depth_qty: executable_depth_qty(
            summary.map_or(0.0, |summary| summary.visible_ask_quantity),
            nearest_depth.map(|depth| depth.ask_notional_usdt),
            price,
        ),
        bid_change_pct_30s: nearest_depth.and_then(|depth| depth.bid_change_pct_30s),
        ask_change_pct_30s: nearest_depth.and_then(|depth| depth.ask_change_pct_30s),
        oi_change_pct: primary.features.oi_change_pct,
        oi_is_stale: primary.features.oi_is_stale,
    }
}

fn executable_depth_qty(
    full_book_quantity: f64,
    nearest_band_notional: Option<f64>,
    price: f64,
) -> f64 {
    let nearest_band_quantity = nearest_band_notional.and_then(|notional| {
        (price.is_finite() && price > 0.0 && notional.is_finite() && notional > 0.0)
            .then_some(notional / price)
    });
    nearest_band_quantity.unwrap_or_else(|| {
        if full_book_quantity.is_finite() && full_book_quantity > 0.0 {
            full_book_quantity
        } else {
            0.0
        }
    })
}

fn signal_relative_price_geometry(
    _liquidity_window_open: f64,
    primary: &ContractCandidate,
) -> (f64, f64) {
    let signal_price = primary.draft.entry_price;
    (signal_price, signal_price)
}

fn directional_probability_primary(
    primary: &ContractCandidate,
    estimate: &MonteCarloEstimateV1,
) -> anyhow::Result<Option<ContractCandidate>> {
    let probabilities = CrowdProbabilitiesV1::from_monte_carlo(estimate)?;
    if probabilities.leading_direction().is_none() {
        return Ok(None);
    }
    let mut probability_primary = primary.clone();
    probability_primary.apply_probabilities(probabilities)?;
    Ok(Some(probability_primary))
}

fn accumulate_snapshot_trades(
    reservoir: &mut TradeReservoir,
    observed_at_ms: i64,
    trades: &[AggTradeSnapshot],
) -> TradeReservoirSnapshotV1 {
    reservoir.observe(observed_at_ms, monte_carlo_trades(trades))
}

fn monte_carlo_trades(trades: &[AggTradeSnapshot]) -> Vec<MonteCarloTradeV1> {
    trades
        .iter()
        .filter_map(|trade| {
            Some(MonteCarloTradeV1 {
                aggregate_trade_id: trade.aggregate_trade_id?,
                ts_ms: trade.ts.timestamp_millis(),
                price: trade.price,
                quantity: trade.quantity,
                aggressive_buy: trade.aggressive_buy,
            })
        })
        .collect()
}

#[cfg(test)]
fn commit_candidate_snapshot(
    contracts: &mut ContractBook,
    candidates: Vec<ContractCandidate>,
) -> anyhow::Result<Vec<ContractBookUpdate>> {
    if candidates.is_empty() {
        return Ok(Vec::new());
    }
    contracts.observe_batch_with_monte_carlo(ContractCandidateBatch::new(candidates)?, |_| {
        MonteCarloEstimateV1::ready(
            1,
            1_000,
            100_000.0,
            100_000.0,
            0.72,
            0.18,
            0.10,
            0.61,
            0.39,
            0.58,
            0.64,
            crate::crowd_entry::monte_carlo::MonteCarloParameterSnapshotV1::default(),
        )
    })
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

fn observe_availability(unavailable: &mut bool, available: bool) -> AvailabilityTransition {
    match (*unavailable, available) {
        (false, false) => {
            *unavailable = true;
            AvailabilityTransition::Degraded
        }
        (true, true) => {
            *unavailable = false;
            AvailabilityTransition::Recovered
        }
        (false, true) | (true, false) => AvailabilityTransition::Unchanged,
    }
}

fn observe_stream_cycle(unavailable: &mut bool, received_event: bool) -> AvailabilityTransition {
    observe_availability(unavailable, received_event)
}

fn probability_observation_identity(
    primary: &ContractCandidate,
    _processing_observed_at_ms: i64,
) -> (String, i64) {
    let signal_ts_ms = primary.draft.signal_ts_ms;
    (
        format!("{}:{signal_ts_ms}", primary.draft.zone_id.as_str()),
        signal_ts_ms,
    )
}

fn restored_formal_contract_ids(
    signal: &crate::crowd_entry::signal_lifecycle::FormalSignalV1,
) -> Vec<ContractId> {
    let direct = ContractId::new(signal.signal_ts_ms, signal.target_ts_ms);
    let mut ids = vec![direct.clone()];
    let observation_id = signal.probabilities.observation_id.as_str();
    if signal.candidate_id != format!("crowd-entry-candidate:{observation_id}") {
        return ids;
    }
    let Some(legacy_signal_ts_ms) = observation_id
        .split(':')
        .next()
        .and_then(|value| value.parse::<i64>().ok())
    else {
        return ids;
    };
    let Ok(legacy_horizon) =
        crate::crowd_entry::horizon::SignalHorizonV1::from_signal(legacy_signal_ts_ms)
    else {
        return ids;
    };
    let legacy = ContractId::new(legacy_horizon.signal_ts_ms, legacy_horizon.target_ts_ms);
    if legacy != direct {
        ids.push(legacy);
    }
    ids
}

fn acknowledged_restored_result(
    settlement: &CrowdEntryMonteCarloSettlementRuntime,
    signal: &crate::crowd_entry::signal_lifecycle::FormalSignalV1,
) -> anyhow::Result<Option<crate::settlement::StoredSettlementResult>> {
    for contract_id in restored_formal_contract_ids(signal) {
        if let Some(result) = settlement.acknowledged_result(&contract_id)? {
            return Ok(Some(result));
        }
    }
    Ok(None)
}

fn probability_runtime_config(config: &Config) -> ProbabilityRuntimeConfigV1 {
    let crowd = &config.crowd_entry_forecast;
    ProbabilityRuntimeConfigV1 {
        lifecycle: SignalLifecycleConfigV1 {
            candidate_min_crowd_probability: crowd.candidate_min_crowd_probability,
            formal_min_conservative_probability: crowd.formal_min_conservative_probability,
            min_probability_gap: crowd.min_probability_gap,
            min_batch_direction_agreement: crowd.min_batch_direction_agreement,
        },
        opposite_episode: OppositeEpisodeConfigV1 {
            min_opposite_probability: crowd.candidate_min_crowd_probability,
            min_probability_migration: crowd.min_reverse_migration,
            min_evidence_categories: 2,
            recovery_original_probability: crowd.candidate_min_crowd_probability,
            recovery_opposite_probability: 1.0 - crowd.candidate_min_crowd_probability,
        },
        conflict_decision: ConflictDecisionConfigV1 {
            formal_min_conservative_probability: crowd.formal_min_conservative_probability,
            min_probability_gap: crowd.min_probability_gap,
            min_reverse_migration: crowd.min_reverse_migration,
            min_batch_direction_agreement: crowd.min_batch_direction_agreement,
        },
        simulation: MonteCarloSimulationConfig {
            path_count: crowd.monte_carlo_paths,
            batch_count: crowd.monte_carlo_batches,
            step_secs: crowd.monte_carlo_step_secs,
            advice_threshold: crowd.monte_carlo_advice_threshold,
        },
    }
}

fn probability_market_transmission(
    primary: &ContractCandidate,
    estimate: &MonteCarloEstimateV1,
) -> bool {
    let Some(price_change_bps) = primary.features.price_change_60s_bps else {
        return false;
    };
    match (estimate.p_up, estimate.p_down) {
        (Some(up), Some(down)) if up > down => price_change_bps > 0.0,
        (Some(up), Some(down)) if down > up => price_change_bps < 0.0,
        _ => false,
    }
}

fn calibration_samples(samples: &[ProbabilityAnalysisSampleV1]) -> Vec<CalibrationSampleV1> {
    samples
        .iter()
        .filter(|sample| {
            sample.simulation_version == MONTE_CARLO_VERSION
                && sample.timely
                && sample.event_up.is_some()
                && sample.raw_p_up.is_finite()
                && (0.0..=1.0).contains(&sample.raw_p_up)
        })
        .map(|sample| CalibrationSampleV1 {
            settlement_id: sample.settlement_id.clone(),
            target_ts_ms: sample.target_ts_ms,
            simulation_version: sample.simulation_version.clone(),
            timely: sample.timely,
            event_up: sample.event_up,
            raw_p_up: sample.raw_p_up,
        })
        .collect()
}

fn probability_analysis_sample(
    result: &CrowdEntryMonteCarloSettlementResult,
    previous_settlement_target_ts_ms: Option<i64>,
) -> Option<ProbabilityAnalysisSampleV1> {
    let final_probability = result.final_probability.as_ref()?;
    let raw_p_up = result.monte_carlo.p_up?;
    let event_up = match result.event_direction.as_deref() {
        Some("up") => Some(true),
        Some("down") => Some(false),
        _ => None,
    };
    let parameters = &result.monte_carlo.parameter_snapshot;
    Some(ProbabilityAnalysisSampleV1 {
        settlement_id: result.settlement_id.clone(),
        signal_ts_ms: result.signal_ts_ms,
        target_ts_ms: result.target_ts_ms,
        timely: result.timely,
        simulation_version: result.monte_carlo.version.clone(),
        raw_p_up,
        final_p_up: final_probability.final_up,
        event_up,
        features: FailureFeatureSnapshotV1 {
            absorption: parameters.absorption,
            oi_change_pct: parameters.oi_change_pct,
            price_change_60s_bps: parameters.price_change_60s_bps,
            short_flow_net_qty: parameters.short_flow_net_qty,
            long_flow_net_qty: parameters.long_flow_net_qty,
            bid_change_pct_30s: parameters.bid_change_pct_30s,
            ask_change_pct_30s: parameters.ask_change_pct_30s,
            remaining_volatility_bps: parameters.remaining_volatility_bps,
            previous_settlement_target_ts_ms,
        },
    })
}

fn raw_opposite_evidence(
    controller: &ProbabilityRuntimeController,
    primary: &ContractCandidate,
) -> RawOppositeEvidenceV1 {
    let original_direction = match controller.lifecycle().state() {
        LifecycleStateV1::Candidate(candidate) => Some(candidate.crowd_direction),
        LifecycleStateV1::ConflictReview(review) => Some(review.candidate.crowd_direction),
        LifecycleStateV1::DataHold(held) => Some(held.candidate.crowd_direction),
        LifecycleStateV1::Idle
        | LifecycleStateV1::FormalFrozen(_)
        | LifecycleStateV1::Cancelled(_)
        | LifecycleStateV1::Settled(_) => None,
    };
    let Some(original_direction) = original_direction else {
        return RawOppositeEvidenceV1::default();
    };
    let buy_acceleration = primary
        .features
        .aggressive_buy_acceleration
        .unwrap_or_default();
    let sell_acceleration = primary
        .features
        .aggressive_sell_acceleration
        .unwrap_or_default();
    let cvd = primary.features.cvd_delta_60s.unwrap_or_default();
    let price_change = primary.features.price_change_60s_bps.unwrap_or_default();
    let opposite_flow = match original_direction {
        ForecastDirection::Long => sell_acceleration > buy_acceleration,
        ForecastDirection::Short => buy_acceleration > sell_acceleration,
    };
    let opposite_cvd = match original_direction {
        ForecastDirection::Long => cvd < 0.0,
        ForecastDirection::Short => cvd > 0.0,
    };
    let opposite_depth = matches!(
        (original_direction, primary.features.depth_pressure),
        (
            ForecastDirection::Long,
            crate::liquidity::domain::types::DepthPressure::SellStrengthening
        ) | (
            ForecastDirection::Short,
            crate::liquidity::domain::types::DepthPressure::BuyStrengthening
        )
    );
    let original_transmission_failed = match original_direction {
        ForecastDirection::Long => price_change <= 0.0,
        ForecastDirection::Short => price_change >= 0.0,
    };
    RawOppositeEvidenceV1 {
        aggressive_flow_reversed: opposite_flow,
        cvd_reversed_or_collapsed: opposite_cvd,
        zone_reclaimed_or_lost: !primary.features.inside_zone,
        depth_absorption_or_migration: opposite_depth,
        oi_price_support: primary
            .features
            .oi_change_pct
            .is_some_and(|change| change > 0.0 && opposite_cvd),
        original_transmission_failed,
    }
}

fn runtime_update_released_formal_signal(
    update: &RuntimeProbabilityUpdate,
) -> Option<&crate::crowd_entry::signal_lifecycle::FormalSignalV1> {
    match update {
        RuntimeProbabilityUpdate::Lifecycle(LifecycleUpdate::FormalReleased(signal))
        | RuntimeProbabilityUpdate::PairedReview {
            lifecycle: LifecycleUpdate::FormalReleased(signal),
            ..
        } => Some(signal),
        RuntimeProbabilityUpdate::NotReady(_)
        | RuntimeProbabilityUpdate::Lifecycle(_)
        | RuntimeProbabilityUpdate::PairedReview { .. } => None,
    }
}

fn record_acknowledged_probability_settlement(
    controller: &mut ProbabilityRuntimeController,
    journals: &mut ProbabilityRuntimeJournals,
    state_store: &RuntimeStateStore,
    result: &CrowdEntryMonteCarloSettlementResult,
) -> anyhow::Result<RuntimeProbabilityUpdate> {
    let expected_contract_id = ContractId::new(result.signal_ts_ms, result.target_ts_ms);
    ensure!(
        result.contract_id == expected_contract_id.as_str(),
        "acknowledged Crowd Entry contract identity changed"
    );
    let expected_settlement_id = SettlementId::new(
        SettlementLane::CrowdEntryForecast,
        expected_contract_id.as_str(),
    )?;
    ensure!(
        result.settlement_id == expected_settlement_id.as_str(),
        "acknowledged Crowd Entry settlement identity changed"
    );
    let expected_signal_id = format!(
        "crowd-entry-formal:v1:{}:{}",
        result.signal_ts_ms, result.target_ts_ms
    );
    let matches_current = controller
        .lifecycle()
        .formal_signal()
        .is_some_and(|signal| {
            signal.signal_id == expected_signal_id
                && signal.signal_ts_ms == result.signal_ts_ms
                && signal.target_ts_ms == result.target_ts_ms
        });
    let update = if matches_current {
        controller.settle(result.settlement_id.as_str())?
    } else {
        RuntimeProbabilityUpdate::Lifecycle(LifecycleUpdate::Settled(SettledSignalV1 {
            signal_id: expected_signal_id,
            settlement_id: result.settlement_id.clone(),
        }))
    };
    record_probability_runtime_update(
        journals,
        state_store,
        controller.lifecycle().state(),
        &update,
    )?;
    Ok(update)
}

fn handoff_due_probability_signal(
    controller: &mut ProbabilityRuntimeController,
    journals: &mut ProbabilityRuntimeJournals,
    state_store: &RuntimeStateStore,
    observed_at_ms: i64,
) -> anyhow::Result<bool> {
    let due = controller
        .lifecycle()
        .formal_signal()
        .is_some_and(|signal| observed_at_ms >= signal.target_ts_ms);
    if !due {
        return Ok(false);
    }
    let update = controller.handoff_to_settlement(observed_at_ms)?;
    record_probability_runtime_update(
        journals,
        state_store,
        controller.lifecycle().state(),
        &update,
    )?;
    Ok(true)
}

fn record_probability_runtime_update(
    journals: &mut ProbabilityRuntimeJournals,
    state_store: &RuntimeStateStore,
    state: &LifecycleStateV1,
    update: &RuntimeProbabilityUpdate,
) -> anyhow::Result<()> {
    if let RuntimeProbabilityUpdate::NotReady(_) = update {
        return Ok(());
    }
    if let RuntimeProbabilityUpdate::PairedReview { comparison, .. } = update {
        append_probability_event(
            &mut journals.probability_paths_journal,
            &format!("paired-review:{}", comparison.seed),
            "paired_conflict_review",
            comparison.as_ref(),
        )?;
    }
    let lifecycle = match update {
        RuntimeProbabilityUpdate::Lifecycle(lifecycle)
        | RuntimeProbabilityUpdate::PairedReview { lifecycle, .. } => lifecycle,
        RuntimeProbabilityUpdate::NotReady(_) => unreachable!(),
    };
    match lifecycle {
        LifecycleUpdate::CandidateCreated(candidate) => append_probability_event(
            &mut journals.candidate_events_journal,
            &format!("{}:created", candidate.candidate_id),
            "candidate_created",
            candidate,
        )?,
        LifecycleUpdate::CandidateUpdated(candidate) => append_probability_event(
            &mut journals.candidate_events_journal,
            &format!(
                "{}:updated:{}",
                candidate.candidate_id, candidate.latest.observation_id
            ),
            "candidate_updated",
            candidate,
        )?,
        LifecycleUpdate::ConflictReviewRequested(request) => append_probability_event(
            &mut journals.candidate_events_journal,
            &request.reverse_event_id,
            "conflict_review_requested",
            request,
        )?,
        LifecycleUpdate::CandidateCancelled {
            candidate_id,
            reason,
        } => append_probability_event(
            &mut journals.candidate_events_journal,
            &format!("{candidate_id}:cancelled"),
            "candidate_cancelled",
            &serde_json::json!({"candidate_id": candidate_id, "reason": reason}),
        )?,
        LifecycleUpdate::FormalReleased(signal) => append_probability_event(
            &mut journals.formal_signals_journal,
            &signal.signal_id,
            "formal_signal_released",
            signal,
        )?,
        LifecycleUpdate::PathEvent(event) => append_probability_event(
            &mut journals.path_events_journal,
            &format!("{}:{}", event.signal_id, event.reverse_event_id),
            "formal_signal_path_event",
            event,
        )?,
        LifecycleUpdate::SettlementHandedOff(handoff) => append_probability_event(
            &mut journals.formal_signals_journal,
            &format!("{}:settlement-handoff", handoff.signal_id),
            "formal_signal_handed_off_to_settlement",
            handoff,
        )?,
        LifecycleUpdate::Settled(settled) => append_probability_event(
            &mut journals.settlements_journal,
            &settled.settlement_id,
            "formal_signal_settled",
            settled,
        )?,
        LifecycleUpdate::None | LifecycleUpdate::DataHeld | LifecycleUpdate::DataRecovered => {}
    }
    state_store.save(state)?;
    Ok(())
}

fn append_probability_event(
    journal: &mut EventJournal,
    event_id: &str,
    event_type: &str,
    payload: &impl serde::Serialize,
) -> anyhow::Result<()> {
    let event = VersionedJournalEventV1::new(
        event_id,
        event_type,
        serde_json::to_value(payload).context("serialize probability lifecycle event")?,
    )?;
    journal.append(&event)?;
    Ok(())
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
