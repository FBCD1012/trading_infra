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

pub fn task_draft(
    registered: &RegisteredForecast,
    advice: Option<&StructuralAdviceV1>,
    max_lag_ms: i64,
) -> anyhow::Result<SettlementTaskDraft> {
    ensure!(
        registered.draft.target_ts_ms == window_target_ms(registered.draft.signal_ts_ms),
        "crowd-entry target is not the current wall-clock window boundary"
    );
    ensure!(
        registered.draft.window_start_ms == window_start_ms(registered.draft.signal_ts_ms),
        "crowd-entry window start does not match signal timestamp"
    );
    let forecast_id = registered.draft.forecast_id.as_str();
    if let Some(advice) = advice {
        ensure!(
            advice.forecast_id == forecast_id,
            "crowd-entry advice forecast identity does not match registration"
        );
        ensure!(
            advice.zone_id == registered.draft.zone_id.as_str(),
            "crowd-entry advice zone identity does not match registration"
        );
        ensure!(
            advice.signal_ts_ms == registered.draft.signal_ts_ms
                && advice.target_ts_ms == registered.draft.target_ts_ms,
            "crowd-entry advice timestamps do not match registration"
        );
        ensure!(
            !advice.calibrated,
            "crowd-entry structural advice must remain uncalibrated"
        );
    }
    let payload = CrowdEntrySettlementPayload {
        forecast_id: forecast_id.to_owned(),
        direction: registered.draft.direction,
        signal_ts_ms: registered.draft.signal_ts_ms,
        window_start_ms: registered.draft.window_start_ms,
        target_ts_ms: registered.draft.target_ts_ms,
        entry_price: registered.draft.entry_price,
        p_crowd_long: registered.draft.crowd_probabilities.p_long,
        p_crowd_short: registered.draft.crowd_probabilities.p_short,
        p_crowd_inactive: registered.draft.crowd_probabilities.p_inactive,
        advice: advice.cloned(),
    };
    Ok(SettlementTaskDraft {
        settlement_id: SettlementId::new(SettlementLane::CrowdEntryForecast, forecast_id)?,
        trace_id: format!("crowd-entry:{forecast_id}"),
        lane: SettlementLane::CrowdEntryForecast,
        adapter_version: ADAPTER_VERSION.to_owned(),
        payload_version: PAYLOAD_VERSION.to_owned(),
        payload_json: serde_json::to_value(payload)?,
        target_ts_ms: registered.draft.target_ts_ms,
        max_lag_ms,
        price_protocol: SETTLEMENT_PRICE_PROTOCOL.to_owned(),
        track_extrema: true,
    })
}

pub fn contract_task_draft(
    registered: &RegisteredContract,
    max_lag_ms: i64,
) -> anyhow::Result<SettlementTaskDraft> {
    ensure!(
        registered.target_ts_ms == window_target_ms(registered.signal_ts_ms),
        "crowd-entry contract target is not the current wall-clock window boundary"
    );
    ensure!(
        registered.window_start_ms == window_start_ms(registered.signal_ts_ms),
        "crowd-entry contract window start does not match signal timestamp"
    );
    ensure!(
        registered.advice.forecast_id == registered.forecast_id.as_str(),
        "crowd-entry contract advice forecast identity does not match registration"
    );
    ensure!(
        registered.advice.zone_id == registered.primary.draft.zone_id.as_str(),
        "crowd-entry contract advice primary zone does not match registration"
    );
    ensure!(
        !registered.advice.calibrated,
        "crowd-entry contract advice must remain uncalibrated"
    );
    let payload = CrowdEntryContractSettlementPayload {
        contract_id: registered.contract_id.as_str().to_owned(),
        forecast_id: registered.forecast_id.as_str().to_owned(),
        direction: registered.primary.draft.direction,
        signal_ts_ms: registered.signal_ts_ms,
        window_start_ms: registered.window_start_ms,
        target_ts_ms: registered.target_ts_ms,
        entry_price: registered.entry_price,
        p_crowd_long: registered.primary.draft.crowd_probabilities.p_long,
        p_crowd_short: registered.primary.draft.crowd_probabilities.p_short,
        p_crowd_inactive: registered.primary.draft.crowd_probabilities.p_inactive,
        primary_zone_id: registered.primary.draft.zone_id.as_str().to_owned(),
        resonance_zone_ids: registered
            .resonance
            .iter()
            .map(|candidate| candidate.draft.zone_id.as_str().to_owned())
            .collect(),
        initial_conflict_zone_ids: registered
            .initial_conflicts
            .iter()
            .map(|candidate| candidate.draft.zone_id.as_str().to_owned())
            .collect(),
        advice: registered.advice.clone(),
    };
    let contract_id = registered.contract_id.as_str();
    Ok(SettlementTaskDraft {
        settlement_id: SettlementId::new(SettlementLane::CrowdEntryForecast, contract_id)?,
        trace_id: format!("crowd-entry-contract:{contract_id}"),
        lane: SettlementLane::CrowdEntryForecast,
        adapter_version: CONTRACT_ADAPTER_VERSION.to_owned(),
        payload_version: CONTRACT_PAYLOAD_VERSION.to_owned(),
        payload_json: serde_json::to_value(payload)?,
        target_ts_ms: registered.target_ts_ms,
        max_lag_ms,
        price_protocol: SETTLEMENT_PRICE_PROTOCOL.to_owned(),
        track_extrema: true,
    })
}
