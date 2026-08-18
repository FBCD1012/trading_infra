use super::*;

pub fn monte_carlo_task_draft(
    registered: &RegisteredContract,
    max_lag_ms: i64,
) -> anyhow::Result<SettlementTaskDraft> {
    monte_carlo_task_draft_with_probability(registered, None, max_lag_ms)
}

pub fn joint_path_task_draft(
    signal: &JointPathFrozenSignalV1,
    max_lag_ms: i64,
) -> anyhow::Result<SettlementTaskDraft> {
    ensure!(
        signal.protocol_version == JOINT_PATH_PROTOCOL_VERSION,
        "unsupported Crowd Entry joint-path task protocol"
    );
    ensure!(
        signal.oos_validation_state == JointPathCalibrationStateV1::Accepted,
        "Crowd Entry joint-path task requires accepted OOS validation"
    );
    ensure!(
        signal.target_ts_ms == signal.signal_ts_ms.saturating_add(600_000),
        "Crowd Entry joint-path task target is not exactly T0+600 seconds"
    );
    let payload = CrowdEntryJointPathSettlementPayloadV1 {
        signal: signal.clone(),
    };
    Ok(SettlementTaskDraft {
        settlement_id: SettlementId::new(SettlementLane::CrowdEntryForecast, &signal.signal_id)?,
        trace_id: format!("crowd-entry-joint-path:{}", signal.signal_id),
        lane: SettlementLane::CrowdEntryForecast,
        adapter_version: JOINT_PATH_ADAPTER_VERSION.to_owned(),
        payload_version: JOINT_PATH_PAYLOAD_VERSION.to_owned(),
        payload_json: serde_json::to_value(payload)?,
        target_ts_ms: signal.target_ts_ms,
        max_lag_ms,
        price_protocol: SETTLEMENT_PRICE_PROTOCOL.to_owned(),
        track_extrema: true,
    })
}

pub fn dual_shadow_first_ready_task_draft(
    freeze: &ShadowProbabilityFreezeV1,
    max_lag_ms: i64,
) -> anyhow::Result<SettlementTaskDraft> {
    dual_shadow_task_draft(
        CrowdEntryDualShadowSettlementPayloadV1::FirstReady {
            freeze: freeze.clone(),
        },
        max_lag_ms,
    )
}

pub fn dual_shadow_comparison_task_draft(
    comparison: &ShadowComparisonFreezeV1,
    max_lag_ms: i64,
) -> anyhow::Result<SettlementTaskDraft> {
    dual_shadow_task_draft(
        CrowdEntryDualShadowSettlementPayloadV1::Comparison {
            comparison: comparison.clone(),
        },
        max_lag_ms,
    )
}

fn dual_shadow_task_draft(
    payload: CrowdEntryDualShadowSettlementPayloadV1,
    max_lag_ms: i64,
) -> anyhow::Result<SettlementTaskDraft> {
    validate_dual_shadow_payload(&payload)?;
    let settlement_key = payload.settlement_key().to_owned();
    let (_, freeze_kind, _signal_ts_ms, target_ts_ms, _, _, _) = payload.settlement_values();
    Ok(SettlementTaskDraft {
        settlement_id: SettlementId::new(SettlementLane::CrowdEntryForecast, &settlement_key)?,
        trace_id: format!("crowd-entry-dual-shadow:{freeze_kind}:{settlement_key}"),
        lane: SettlementLane::CrowdEntryForecast,
        adapter_version: DUAL_SHADOW_ADAPTER_VERSION.to_owned(),
        payload_version: DUAL_SHADOW_PAYLOAD_VERSION.to_owned(),
        payload_json: serde_json::to_value(payload)?,
        target_ts_ms,
        max_lag_ms,
        price_protocol: SETTLEMENT_PRICE_PROTOCOL.to_owned(),
        track_extrema: false,
    })
}

pub fn monte_carlo_task_draft_with_probability(
    registered: &RegisteredContract,
    final_probability: Option<&FinalProbabilityEstimateV1>,
    max_lag_ms: i64,
) -> anyhow::Result<SettlementTaskDraft> {
    ensure!(
        registered.window_start_ms == registered.signal_ts_ms,
        "crowd-entry Monte Carlo signal-relative start changed"
    );
    SignalHorizonV1 {
        signal_ts_ms: registered.signal_ts_ms,
        target_ts_ms: registered.target_ts_ms,
    }
    .validate()?;
    let monte_carlo = registered
        .monte_carlo
        .as_ref()
        .context("registered contract has no frozen Monte Carlo output")?;
    ensure!(
        monte_carlo.signal_price == registered.entry_price
            && monte_carlo.window_open_price == registered.entry_price,
        "frozen signal-relative Monte Carlo baseline changed"
    );
    let payload = CrowdEntryMonteCarloSettlementPayload {
        horizon_protocol: SIGNAL_RELATIVE_HORIZON_PROTOCOL.to_owned(),
        contract_id: registered.contract_id.as_str().to_owned(),
        forecast_id: registered.forecast_id.as_str().to_owned(),
        signal_ts_ms: registered.signal_ts_ms,
        window_start_ms: registered.window_start_ms,
        target_ts_ms: registered.target_ts_ms,
        window_open_price: monte_carlo.window_open_price,
        signal_price: registered.entry_price,
        monte_carlo: monte_carlo.clone(),
        final_probability: final_probability.cloned(),
    };
    let contract_id = registered.contract_id.as_str();
    Ok(SettlementTaskDraft {
        settlement_id: SettlementId::new(SettlementLane::CrowdEntryForecast, contract_id)?,
        trace_id: format!("crowd-entry-monte-carlo:{contract_id}"),
        lane: SettlementLane::CrowdEntryForecast,
        adapter_version: MONTE_CARLO_ADAPTER_VERSION.to_owned(),
        payload_version: MONTE_CARLO_PAYLOAD_VERSION.to_owned(),
        payload_json: serde_json::to_value(payload)?,
        target_ts_ms: registered.target_ts_ms,
        max_lag_ms,
        price_protocol: SETTLEMENT_PRICE_PROTOCOL.to_owned(),
        track_extrema: true,
    })
}
