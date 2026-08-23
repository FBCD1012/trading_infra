use super::*;
use crate::crowd_entry::{
    joint_path::JOINT_PATH_PROTOCOL_VERSION, joint_path_model::JointPathCalibrationStateV1,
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
