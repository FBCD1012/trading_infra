use super::*;
use crate::crowd_entry::{
    dual_shadow::DUAL_SHADOW_HORIZON_MS, joint_path::JOINT_PATH_PROTOCOL_VERSION,
    joint_path_model::JointPathCalibrationStateV1,
};
use anyhow::ensure;

pub fn resolve_crowd_entry_monte_carlo_payload(
    payload: &CrowdEntryMonteCarloSettlementPayload,
    evidence: &SettlementEvidence,
) -> anyhow::Result<CrowdEntryMonteCarloSettlementResult> {
    validate_signal_relative_payload(payload)?;
    let expected_id = SettlementId::new(SettlementLane::CrowdEntryForecast, &payload.contract_id)?;
    ensure!(
        evidence.settlement_id == expected_id,
        "crowd-entry Monte Carlo settlement identity changed"
    );
    ensure!(
        payload.target_ts_ms == evidence.target_ts_ms,
        "crowd-entry Monte Carlo settlement target changed"
    );
    let timely = evidence.timely;
    let event_direction = timely.then(|| {
        if evidence.price > payload.signal_price {
            "up".to_owned()
        } else if evidence.price < payload.signal_price {
            "down".to_owned()
        } else {
            "flat".to_owned()
        }
    });
    let scored_up_probability = payload
        .final_probability
        .as_ref()
        .map(|probability| probability.final_up)
        .or(payload.monte_carlo.p_up);
    let up_probability_squared_error = if timely {
        match (scored_up_probability, event_direction.as_deref()) {
            (Some(probability), Some("up")) => Some((probability - 1.0).powi(2)),
            (Some(probability), Some("down")) => Some(probability.powi(2)),
            _ => None,
        }
    } else {
        None
    };
    let crowd_path_observation = if timely {
        payload
            .monte_carlo
            .crowd_path
            .as_ref()
            .map(|path| crowd_path_settlement_observation(payload, evidence, path))
            .transpose()?
    } else {
        None
    };
    Ok(CrowdEntryMonteCarloSettlementResult {
        schema_version: MONTE_CARLO_SETTLEMENT_SCHEMA_VERSION.to_owned(),
        result_version: MONTE_CARLO_RESULT_VERSION.to_owned(),
        settlement_id: expected_id.as_str().to_owned(),
        contract_id: payload.contract_id.clone(),
        forecast_id: payload.forecast_id.clone(),
        signal_ts_ms: payload.signal_ts_ms,
        window_start_ms: payload.window_start_ms,
        target_ts_ms: payload.target_ts_ms,
        actual_ts_ms: evidence.actual_ts_ms,
        lag_ms: evidence.lag_ms,
        timely,
        window_open_price: payload.window_open_price,
        signal_price: payload.signal_price,
        settlement_price: evidence.price,
        event_direction,
        up_probability_squared_error,
        price_protocol: SETTLEMENT_PRICE_PROTOCOL.to_owned(),
        monte_carlo: payload.monte_carlo.clone(),
        final_probability: payload.final_probability.clone(),
        crowd_path_observation,
    })
}

pub fn resolve_crowd_entry_joint_path_payload(
    payload: &CrowdEntryJointPathSettlementPayloadV1,
    evidence: &SettlementEvidence,
) -> anyhow::Result<CrowdEntryJointPathSettlementResultV1> {
    let signal = &payload.signal;
    ensure!(
        signal.protocol_version == JOINT_PATH_PROTOCOL_VERSION,
        "unsupported Crowd Entry joint-path settlement protocol"
    );
    ensure!(
        signal.oos_validation_state == JointPathCalibrationStateV1::Accepted,
        "Crowd Entry joint-path settlement requires accepted OOS validation"
    );
    ensure!(
        signal.target_ts_ms == signal.signal_ts_ms.saturating_add(600_000),
        "Crowd Entry joint-path target is not exactly T0+600 seconds"
    );
    let expected_id = SettlementId::new(SettlementLane::CrowdEntryForecast, &signal.signal_id)?;
    ensure!(
        evidence.settlement_id == expected_id,
        "Crowd Entry joint-path settlement identity changed"
    );
    ensure!(
        evidence.target_ts_ms == signal.target_ts_ms,
        "Crowd Entry joint-path settlement target changed"
    );
    let actual_direction = evidence
        .timely
        .then(|| {
            if evidence.price > signal.entry_price {
                Some(EventContractDirection::Up)
            } else if evidence.price < signal.entry_price {
                Some(EventContractDirection::Down)
            } else {
                None
            }
        })
        .flatten();
    let prediction_correct = actual_direction.map(|actual| actual == signal.recommended_direction);
    let brier_score = if evidence.timely {
        actual_direction.map(|actual| {
            let outcome = if actual == EventContractDirection::Up {
                1.0
            } else {
                0.0
            };
            (signal.calibrated_p_up - outcome).powi(2)
        })
    } else {
        None
    };
    Ok(CrowdEntryJointPathSettlementResultV1 {
        schema_version: JOINT_PATH_SETTLEMENT_SCHEMA_VERSION.to_owned(),
        result_version: JOINT_PATH_RESULT_VERSION.to_owned(),
        settlement_id: expected_id.as_str().to_owned(),
        signal: signal.clone(),
        actual_ts_ms: evidence.actual_ts_ms,
        lag_ms: evidence.lag_ms,
        timely: evidence.timely,
        settlement_price: evidence.price,
        actual_direction,
        prediction_correct,
        brier_score,
        price_protocol: SETTLEMENT_PRICE_PROTOCOL.to_owned(),
    })
}

pub fn resolve_crowd_entry_dual_shadow_payload(
    payload: &CrowdEntryDualShadowSettlementPayloadV1,
    evidence: &SettlementEvidence,
) -> anyhow::Result<CrowdEntryDualShadowSettlementResultV1> {
    validate_dual_shadow_payload(payload)?;
    let expected_id =
        SettlementId::new(SettlementLane::CrowdEntryForecast, payload.settlement_key())?;
    ensure!(
        evidence.settlement_id == expected_id,
        "Crowd Entry dual-shadow settlement identity changed"
    );
    let (opportunity_id, freeze_kind, signal_ts_ms, target_ts_ms, trigger_price, v5_p_up, v6_p_up) =
        payload.settlement_values();
    ensure!(
        evidence.target_ts_ms == target_ts_ms,
        "Crowd Entry dual-shadow settlement target changed"
    );
    let actual_up = if evidence.timely {
        if evidence.price > trigger_price {
            Some(true)
        } else if evidence.price < trigger_price {
            Some(false)
        } else {
            None
        }
    } else {
        None
    };
    let brier = |probability: Option<f64>| {
        probability.zip(actual_up).map(|(probability, actual_up)| {
            let outcome = if actual_up { 1.0 } else { 0.0 };
            (probability - outcome).powi(2)
        })
    };
    Ok(CrowdEntryDualShadowSettlementResultV1 {
        schema_version: DUAL_SHADOW_SETTLEMENT_SCHEMA_VERSION.to_owned(),
        result_version: DUAL_SHADOW_RESULT_VERSION.to_owned(),
        record: DualShadowSettlementRecordV1 {
            settlement_id: payload.settlement_key().to_owned(),
            opportunity_id: opportunity_id.to_owned(),
            freeze_kind: freeze_kind.to_owned(),
            signal_ts_ms,
            target_ts_ms,
            actual_ts_ms: evidence.actual_ts_ms,
            lag_ms: evidence.lag_ms,
            timely: evidence.timely,
            trigger_price,
            settlement_price: evidence.price,
            actual_up,
            v5_p_up,
            v6_p_up,
            v5_brier: brier(v5_p_up),
            v6_brier: brier(v6_p_up),
            price_protocol: SETTLEMENT_PRICE_PROTOCOL.to_owned(),
        },
    })
}

pub(super) fn validate_dual_shadow_payload(
    payload: &CrowdEntryDualShadowSettlementPayloadV1,
) -> anyhow::Result<()> {
    let validate_probability = |probability: f64| {
        ensure!(
            probability.is_finite() && (0.0..=1.0).contains(&probability),
            "Crowd Entry dual-shadow probability is invalid"
        );
        Ok(())
    };
    let validate_common = |settlement_id: &str,
                           opportunity_id: &str,
                           signal_ts_ms: i64,
                           target_ts_ms: i64,
                           trigger_price: f64| {
        ensure!(
            !settlement_id.trim().is_empty() && !opportunity_id.trim().is_empty(),
            "Crowd Entry dual-shadow identity is empty"
        );
        ensure!(
            target_ts_ms == signal_ts_ms.saturating_add(DUAL_SHADOW_HORIZON_MS),
            "Crowd Entry dual-shadow target is not exactly T0+600 seconds"
        );
        ensure!(
            trigger_price.is_finite() && trigger_price > 0.0,
            "Crowd Entry dual-shadow trigger price is invalid"
        );
        Ok(())
    };
    match payload {
        CrowdEntryDualShadowSettlementPayloadV1::FirstReady { freeze } => {
            ensure!(
                !freeze.freeze_id.trim().is_empty(),
                "Crowd Entry dual-shadow freeze ID is empty"
            );
            validate_common(
                &freeze.settlement_id,
                &freeze.opportunity_id,
                freeze.signal_ts_ms,
                freeze.target_ts_ms,
                freeze.trigger_price,
            )?;
            validate_probability(freeze.p_up)?;
        }
        CrowdEntryDualShadowSettlementPayloadV1::Comparison { comparison } => {
            ensure!(
                !comparison.comparison_id.trim().is_empty(),
                "Crowd Entry dual-shadow comparison ID is empty"
            );
            validate_common(
                &comparison.settlement_id,
                &comparison.opportunity_id,
                comparison.signal_ts_ms,
                comparison.target_ts_ms,
                comparison.trigger_price,
            )?;
            ensure!(
                comparison.v5.model == ShadowModelKindV1::V5
                    && comparison.v6.model == ShadowModelKindV1::V6,
                "Crowd Entry dual-shadow comparison legs changed model"
            );
            for leg in [&comparison.v5, &comparison.v6] {
                ensure!(
                    leg.opportunity_id == comparison.opportunity_id
                        && leg.signal_ts_ms == comparison.signal_ts_ms
                        && leg.target_ts_ms == comparison.target_ts_ms
                        && leg.trigger_price == comparison.trigger_price,
                    "Crowd Entry dual-shadow comparison legs are not from one frame"
                );
                validate_probability(leg.p_up)?;
            }
        }
    }
    Ok(())
}

pub fn validate_signal_relative_payload(
    payload: &CrowdEntryMonteCarloSettlementPayload,
) -> anyhow::Result<()> {
    ensure!(
        payload.horizon_protocol == SIGNAL_RELATIVE_HORIZON_PROTOCOL,
        "Crowd Entry payload is not signal-relative"
    );
    ensure!(
        payload.window_start_ms == payload.signal_ts_ms,
        "Crowd Entry signal-relative start changed"
    );
    SignalHorizonV1 {
        signal_ts_ms: payload.signal_ts_ms,
        target_ts_ms: payload.target_ts_ms,
    }
    .validate()?;
    ensure!(
        payload.window_open_price.is_finite() && payload.window_open_price > 0.0,
        "invalid Crowd Entry window open price"
    );
    ensure!(
        payload.signal_price.is_finite() && payload.signal_price > 0.0,
        "invalid Crowd Entry signal price"
    );
    ensure!(
        payload.window_open_price == payload.signal_price,
        "Crowd Entry signal-relative baseline changed"
    );
    ensure!(
        payload.monte_carlo.window_open_price == payload.signal_price
            && payload.monte_carlo.signal_price == payload.signal_price,
        "pending Crowd Entry signal-relative frozen prices changed"
    );
    Ok(())
}

fn crowd_path_settlement_observation(
    payload: &CrowdEntryMonteCarloSettlementPayload,
    evidence: &SettlementEvidence,
    path: &crate::crowd_entry::path_monte_carlo::CrowdPathEstimateV1,
) -> anyhow::Result<CrowdPathSettlementObservationV1> {
    path.validate()?;
    let high = evidence
        .high_price
        .unwrap_or(evidence.price)
        .max(evidence.price)
        .max(payload.signal_price);
    let low = evidence
        .low_price
        .unwrap_or(evidence.price)
        .min(evidence.price)
        .min(payload.signal_price);
    let entry_zone_touched = range_intersects_zone(low, high, path.entry_zone);
    let adverse_zone_touched = range_intersects_zone(low, high, path.adverse_liquidity_zone);
    let reclaimed_by_settlement = adverse_zone_touched
        && match path.primary_direction {
            ForecastDirection::Long => evidence.price >= path.entry_zone.lower,
            ForecastDirection::Short => evidence.price <= path.entry_zone.upper,
        };
    let terminal_relation = match path.primary_direction {
        ForecastDirection::Long if evidence.price > payload.signal_price => "same",
        ForecastDirection::Long if evidence.price < payload.signal_price => "opposite",
        ForecastDirection::Short if evidence.price < payload.signal_price => "same",
        ForecastDirection::Short if evidence.price > payload.signal_price => "opposite",
        ForecastDirection::Long | ForecastDirection::Short => "flat",
    };
    let (settlement_relation, path_mechanism) = if path.joint_v2.is_some() {
        let relation = if !entry_zone_touched {
            SettlementRelation::Unresolved
        } else {
            match terminal_relation {
                "same" => SettlementRelation::Follow,
                "opposite" => SettlementRelation::Opposite,
                _ => SettlementRelation::Flat,
            }
        };
        let mechanism = match relation {
            SettlementRelation::Flat | SettlementRelation::Unresolved => PathMechanism::None,
            SettlementRelation::Follow | SettlementRelation::Opposite
                if adverse_zone_touched && reclaimed_by_settlement =>
            {
                PathMechanism::LiquiditySweepReclaim
            }
            SettlementRelation::Follow | SettlementRelation::Opposite if adverse_zone_touched => {
                PathMechanism::LiquiditySweepNoReclaim
            }
            SettlementRelation::Follow | SettlementRelation::Opposite => PathMechanism::Direct,
        };
        (Some(relation), Some(mechanism))
    } else {
        (None, None)
    };
    Ok(CrowdPathSettlementObservationV1 {
        entry_zone_touched,
        adverse_zone_touched,
        reclaimed_by_settlement,
        terminal_relation: terminal_relation.to_owned(),
        settlement_relation,
        path_mechanism,
    })
}

fn range_intersects_zone(
    low: f64,
    high: f64,
    zone: crate::crowd_entry::forecast::ZoneBand,
) -> bool {
    low <= zone.upper && high >= zone.lower
}
