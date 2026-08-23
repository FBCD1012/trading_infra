use super::*;

pub fn load_candidate_state(path: &Path) -> anyhow::Result<CandidateMiningState> {
    if !path.exists() {
        return Ok(CandidateMiningState::default());
    }
    let bytes = std::fs::read(path)
        .with_context(|| format!("failed to read candidate state {}", path.display()))?;
    let value: serde_json::Value = serde_json::from_slice(&bytes)
        .with_context(|| format!("failed to parse candidate state {}", path.display()))?;
    let schema = value
        .get("schema_version")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("missing");
    anyhow::ensure!(
        schema == CANDIDATE_STATE_SCHEMA_VERSION,
        "unsupported ten-minute candidate state schema `{schema}`"
    );
    serde_json::from_value(value)
        .with_context(|| format!("failed to decode candidate state {}", path.display()))
}

pub fn candidate_protocol_hash(
    config: &TenMinuteCandidateMiningConfig,
    input_protocol: &CandidateInputProtocol,
) -> String {
    candidate_protocol::candidate_protocol_hash(&config.feature_version, input_protocol)
}

pub fn candidate_governance_policy_hash(config: &TenMinuteCandidateMiningConfig) -> String {
    let value = serde_json::json!({
        "algorithm_version": CANDIDATE_ALGORITHM_VERSION,
        "state_schema": CANDIDATE_STATE_SCHEMA_VERSION,
        "calibration_min_events": config.calibration_min_events,
        "calibration_min_span_hours": config.calibration_min_span_hours,
        "calibration_min_events_per_session": config.calibration_min_events_per_session,
        "model_validation_min_events": config.model_validation_min_events,
        "model_validation_max_ece": config.model_validation_max_ece,
        "model_validation_min_actionable_events": config.model_validation_min_actionable_events,
        "drift_window_count": config.drift_window_count,
        "drift_watch_psi": config.drift_watch_psi,
        "drift_block_psi": config.drift_block_psi,
        "max_interaction_order": config.max_interaction_order,
        "max_candidates_per_window": config.max_candidates_per_window,
        "min_samples_per_window": config.min_samples_per_window,
        "min_window_sample_coverage_ratio": config.min_window_sample_coverage_ratio,
        "max_active_candidates": config.max_active_candidates,
        "max_active_contexts_per_family": config.max_active_contexts_per_family,
        "max_fdr_q": config.max_fdr_q,
        "nomination": config.nomination,
        "review": config.review,
        "rejection": config.rejection,
    });
    stable_hash(&value.to_string())
}

pub fn persist_candidate_state_atomic(
    path: &Path,
    state: &CandidateMiningState,
) -> anyhow::Result<()> {
    anyhow::ensure!(
        state.schema_version == CANDIDATE_STATE_SCHEMA_VERSION,
        "refusing to persist unsupported candidate state schema"
    );
    trading_infra::storage::atomic_json::write_pretty_durable(path, state)
}

pub fn persist_candidate_report_atomic<T: Serialize>(
    path: &Path,
    report: &T,
) -> anyhow::Result<()> {
    trading_infra::storage::atomic_json::write_pretty_durable(path, report)
}

pub fn persist_fair_model_atomic(
    path: &Path,
    model: &FrozenTenMinuteFairModel,
) -> anyhow::Result<()> {
    trading_infra::storage::atomic_json::write_pretty_durable(path, model)
}
