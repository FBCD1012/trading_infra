#[cfg(test)]
pub mod tests {
    use super::super::*;
    use crate::{
        crowd_entry::{advice::StructuralAdviceV1, forecast::window_target_ms},
        event_contract::{
            EventContractPayoff, EventOutcome, directional_outcome, up_contract_outcome,
        },
        types::MarketDirection,
    };
    use anyhow::ensure;

    pub fn resolve_crowd_entry_payload(
        payload: &CrowdEntrySettlementPayload,
        evidence: &SettlementEvidence,
    ) -> anyhow::Result<CrowdEntrySettlementResult> {
        resolve_crowd_entry_payload_for_identity(payload, evidence, &payload.forecast_id)
    }

    fn resolve_crowd_entry_payload_for_identity(
        payload: &CrowdEntrySettlementPayload,
        evidence: &SettlementEvidence,
        settlement_identity: &str,
    ) -> anyhow::Result<CrowdEntrySettlementResult> {
        let expected_id =
            SettlementId::new(SettlementLane::CrowdEntryForecast, settlement_identity)?;
        ensure!(
            evidence.settlement_id == expected_id,
            "crowd-entry evidence does not match payload"
        );
        ensure!(
            evidence.target_ts_ms == payload.target_ts_ms,
            "crowd-entry evidence target does not match payload"
        );
        let expected_target = window_target_ms(payload.signal_ts_ms);
        ensure!(
            payload.target_ts_ms == expected_target,
            "crowd-entry payload target is not the wall-clock boundary"
        );

        let observed_aggressive_direction = evidence.aggressive_buy.map(|aggressive_buy| {
            if aggressive_buy {
                ForecastDirection::Long
            } else {
                ForecastDirection::Short
            }
        });
        let event_outcome =
            directional_event_outcome(payload.direction, payload.entry_price, evidence.price);
        let fade_outcome = directional_event_outcome(
            opposite(payload.direction),
            payload.entry_price,
            evidence.price,
        );
        let up_outcome = up_contract_outcome(payload.entry_price, evidence.price);
        let timely = evidence.timely;
        let event_direction = timely.then(|| match up_outcome {
            EventOutcome::Win => "up".to_owned(),
            EventOutcome::Loss => "down".to_owned(),
            EventOutcome::Flat => "flat".to_owned(),
        });
        let advice_correct =
            advice_correct(payload.advice.as_ref(), event_direction.as_deref(), timely);
        let up_probability_squared_error = up_probability_squared_error(
            payload.advice.as_ref(),
            event_direction.as_deref(),
            timely,
        );

        Ok(CrowdEntrySettlementResult {
            schema_version: SETTLEMENT_SCHEMA_VERSION.to_owned(),
            result_version: RESULT_VERSION.to_owned(),
            settlement_id: expected_id.as_str().to_owned(),
            forecast_id: payload.forecast_id.clone(),
            direction: payload.direction,
            signal_ts_ms: payload.signal_ts_ms,
            window_start_ms: payload.window_start_ms,
            target_ts_ms: payload.target_ts_ms,
            actual_ts_ms: evidence.actual_ts_ms,
            lag_ms: evidence.lag_ms,
            timely,
            outcome: if timely {
                event_outcome_label(event_outcome).to_owned()
            } else {
                "INVALID_LATE".to_owned()
            },
            entry_price: payload.entry_price,
            settlement_price: evidence.price,
            intent_observation_protocol: INTENT_OBSERVATION_PROTOCOL.to_owned(),
            observed_aggressive_direction: timely
                .then_some(observed_aggressive_direction)
                .flatten(),
            intent_prediction_correct: timely
                .then(|| {
                    observed_aggressive_direction.map(|observed| observed == payload.direction)
                })
                .flatten(),
            event_direction,
            follow_result_r: timely
                .then(|| EventContractPayoff::standard().realized_r(event_outcome)),
            fade_result_r: timely.then(|| EventContractPayoff::standard().realized_r(fade_outcome)),
            mfe_bps: favorable_extreme_bps(payload, evidence),
            mae_bps: adverse_extreme_bps(payload, evidence),
            price_protocol: SETTLEMENT_PRICE_PROTOCOL.to_owned(),
            advice: payload.advice.clone(),
            advice_correct,
            up_probability_squared_error,
        })
    }

    pub fn resolve_crowd_entry_contract_payload(
        payload: &CrowdEntryContractSettlementPayload,
        evidence: &SettlementEvidence,
    ) -> anyhow::Result<CrowdEntryContractSettlementResult> {
        let legacy_shape = CrowdEntrySettlementPayload {
            forecast_id: payload.forecast_id.clone(),
            direction: payload.direction,
            signal_ts_ms: payload.signal_ts_ms,
            window_start_ms: payload.window_start_ms,
            target_ts_ms: payload.target_ts_ms,
            entry_price: payload.entry_price,
            p_crowd_long: payload.p_crowd_long,
            p_crowd_short: payload.p_crowd_short,
            p_crowd_inactive: payload.p_crowd_inactive,
            advice: Some(payload.advice.clone()),
        };
        let mut base = resolve_crowd_entry_payload_for_identity(
            &legacy_shape,
            evidence,
            &payload.contract_id,
        )?;
        base.schema_version = CONTRACT_SETTLEMENT_SCHEMA_VERSION.to_owned();
        base.result_version = CONTRACT_RESULT_VERSION.to_owned();
        Ok(CrowdEntryContractSettlementResult {
            contract_id: payload.contract_id.clone(),
            primary_zone_id: payload.primary_zone_id.clone(),
            resonance_zone_ids: payload.resonance_zone_ids.clone(),
            initial_conflict_zone_ids: payload.initial_conflict_zone_ids.clone(),
            base,
        })
    }

    fn advice_correct(
        advice: Option<&StructuralAdviceV1>,
        event_direction: Option<&str>,
        timely: bool,
    ) -> Option<bool> {
        if !timely {
            return None;
        }
        match (advice?.recommended_direction?, event_direction?) {
            (EventContractDirection::Up, "up") | (EventContractDirection::Down, "down") => {
                Some(true)
            }
            (EventContractDirection::Up, "down") | (EventContractDirection::Down, "up") => {
                Some(false)
            }
            (_, "flat") | (_, _) => None,
        }
    }

    fn up_probability_squared_error(
        advice: Option<&StructuralAdviceV1>,
        event_direction: Option<&str>,
        timely: bool,
    ) -> Option<f64> {
        if !timely {
            return None;
        }
        let outcome = match event_direction? {
            "up" => 1.0,
            "down" => 0.0,
            "flat" => return None,
            _ => return None,
        };
        Some((advice?.structural_up_probability - outcome).powi(2))
    }

    fn directional_event_outcome(
        direction: ForecastDirection,
        entry_price: f64,
        settlement_price: f64,
    ) -> EventOutcome {
        directional_outcome(
            match direction {
                ForecastDirection::Long => MarketDirection::Long,
                ForecastDirection::Short => MarketDirection::Short,
            },
            entry_price,
            settlement_price,
        )
    }

    const fn opposite(direction: ForecastDirection) -> ForecastDirection {
        match direction {
            ForecastDirection::Long => ForecastDirection::Short,
            ForecastDirection::Short => ForecastDirection::Long,
        }
    }

    const fn event_outcome_label(outcome: EventOutcome) -> &'static str {
        match outcome {
            EventOutcome::Win => "WIN",
            EventOutcome::Loss => "LOSS",
            EventOutcome::Flat => "FLAT",
        }
    }

    fn favorable_extreme_bps(
        payload: &CrowdEntrySettlementPayload,
        evidence: &SettlementEvidence,
    ) -> Option<f64> {
        let price = match payload.direction {
            ForecastDirection::Long => evidence.high_price,
            ForecastDirection::Short => evidence.low_price,
        }?;
        directional_log_return_bps(payload.direction, payload.entry_price, price)
    }

    fn adverse_extreme_bps(
        payload: &CrowdEntrySettlementPayload,
        evidence: &SettlementEvidence,
    ) -> Option<f64> {
        let price = match payload.direction {
            ForecastDirection::Long => evidence.low_price,
            ForecastDirection::Short => evidence.high_price,
        }?;
        directional_log_return_bps(payload.direction, payload.entry_price, price)
    }

    fn directional_log_return_bps(
        direction: ForecastDirection,
        entry_price: f64,
        observed_price: f64,
    ) -> Option<f64> {
        if !entry_price.is_finite()
            || !observed_price.is_finite()
            || entry_price <= 0.0
            || observed_price <= 0.0
        {
            return None;
        }
        let raw = (observed_price / entry_price).ln() * 10_000.0;
        Some(match direction {
            ForecastDirection::Long => raw,
            ForecastDirection::Short => -raw,
        })
    }
}
