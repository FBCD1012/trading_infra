use anyhow::{Context, ensure};
use serde::{Deserialize, Serialize};

use crate::crowd_entry::{
    features::ZoneFeaturesV1,
    forecast::{ForecastDirection, ForecastDraft},
    monte_carlo::{MonteCarloEstimateV1, MonteCarloReadiness},
};

pub const ADVICE_VERSION: &str = "crowd_entry_probability_advice.v1";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum AdviceAction {
    FollowUp,
    FollowDown,
    FadeUp,
    FadeDown,
    Observe,
}

impl AdviceAction {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::FollowUp => "follow_up",
            Self::FollowDown => "follow_down",
            Self::FadeUp => "fade_up",
            Self::FadeDown => "fade_down",
            Self::Observe => "observe",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum EventContractDirection {
    Up,
    Down,
}

impl EventContractDirection {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Up => "up",
            Self::Down => "down",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StructuralAdviceV1 {
    pub advice_version: String,
    pub forecast_id: String,
    pub zone_id: String,
    pub signal_ts_ms: i64,
    pub target_ts_ms: i64,
    pub crowd_direction: ForecastDirection,
    pub crowd_strength: f64,
    pub price_response: f64,
    pub depth_pressure_response: f64,
    pub withdrawal_response: f64,
    pub market_response: f64,
    pub data_quality: f64,
    pub structural_up_probability: f64,
    pub structural_down_probability: f64,
    pub calibrated: bool,
    pub action: AdviceAction,
    pub recommended_direction: Option<EventContractDirection>,
    pub reason_codes: Vec<String>,
    pub missing_data_codes: Vec<String>,
}

/// Produces advice only from a ready Monte Carlo distribution. Raw market
/// observations remain evidence; they never become an independent pseudo-probability.
pub fn estimate_probability_advice(
    draft: &ForecastDraft,
    features: &ZoneFeaturesV1,
    estimate: &MonteCarloEstimateV1,
    advice_threshold: f64,
) -> anyhow::Result<StructuralAdviceV1> {
    ensure!(
        estimate.readiness == MonteCarloReadiness::Ready,
        "probability advice requires a ready Monte Carlo estimate"
    );
    let p_up = estimate.p_up.context("ready estimate is missing p_up")?;
    let p_down = estimate
        .p_down
        .context("ready estimate is missing p_down")?;
    ensure!(
        (p_up + p_down - 1.0).abs() <= 1e-9,
        "event probabilities must sum to one"
    );
    let recommended_direction = if p_up >= advice_threshold {
        Some(EventContractDirection::Up)
    } else if p_down >= advice_threshold {
        Some(EventContractDirection::Down)
    } else {
        None
    };
    let action = match (draft.direction, recommended_direction) {
        (ForecastDirection::Long, Some(EventContractDirection::Up)) => AdviceAction::FollowUp,
        (ForecastDirection::Long, Some(EventContractDirection::Down)) => AdviceAction::FadeDown,
        (ForecastDirection::Short, Some(EventContractDirection::Down)) => AdviceAction::FollowDown,
        (ForecastDirection::Short, Some(EventContractDirection::Up)) => AdviceAction::FadeUp,
        (_, None) => AdviceAction::Observe,
    };
    let price_response = features.price_change_60s_bps.unwrap_or_default().signum();
    let market_response = match recommended_direction {
        Some(EventContractDirection::Up) => p_up - p_down,
        Some(EventContractDirection::Down) => p_down - p_up,
        None => 0.0,
    };
    let mut missing_data_codes = Vec::new();
    if features.oi_change_pct.is_none() || features.oi_is_stale {
        missing_data_codes.push("oi".to_owned());
    }
    if features.bid_change_pct_30s.is_none() || features.ask_change_pct_30s.is_none() {
        missing_data_codes.push("depth".to_owned());
    }

    Ok(StructuralAdviceV1 {
        advice_version: ADVICE_VERSION.to_owned(),
        forecast_id: draft.forecast_id.as_str().to_owned(),
        zone_id: draft.zone_id.as_str().to_owned(),
        signal_ts_ms: draft.signal_ts_ms,
        target_ts_ms: draft.target_ts_ms,
        crowd_direction: draft.direction,
        crowd_strength: match draft.direction {
            ForecastDirection::Long => draft.crowd_probabilities.p_long,
            ForecastDirection::Short => draft.crowd_probabilities.p_short,
        },
        price_response,
        depth_pressure_response: 0.0,
        withdrawal_response: 0.0,
        market_response,
        data_quality: 1.0 - draft.crowd_probabilities.p_inactive,
        structural_up_probability: p_up,
        structural_down_probability: p_down,
        calibrated: false,
        action,
        recommended_direction,
        reason_codes: vec!["monte_carlo_probability".to_owned()],
        missing_data_codes,
    })
}

#[cfg(test)]
mod tests {
    use super::{AdviceAction, estimate_probability_advice};
    use crate::crowd_entry::{
        features::ZoneFeaturesV1,
        forecast::{ForecastDirection, ForecastDraft, ForecastId, ZoneBand, ZoneId, ZoneSource},
        monte_carlo::{MonteCarloEstimateV1, MonteCarloParameterSnapshotV1},
        probability::CrowdProbabilitiesV1,
    };
    use crate::liquidity::domain::types::DepthPressure;

    #[test]
    fn advice_uses_ready_monte_carlo_probability() {
        let zone = ZoneBand::normalized(100_000.0, 5.0).unwrap();
        let zone_id = ZoneId::new(1_000, zone, ZoneSource::Round).unwrap();
        let draft = ForecastDraft {
            forecast_id: ForecastId::new(&zone_id, ForecastDirection::Long),
            zone_id,
            zone,
            sources: vec![ZoneSource::Round],
            direction: ForecastDirection::Long,
            crowd_probabilities: CrowdProbabilitiesV1::new(0.7, 0.2, 0.1).unwrap(),
            signal_ts_ms: 1_000,
            window_start_ms: 1_000,
            target_ts_ms: 601_000,
            entry_price: 100_000.0,
        };
        let features = ZoneFeaturesV1 {
            observed_at_ms: 1_000,
            snapshot_age_ms: 0,
            max_snapshot_age_ms: 2_000,
            remaining_window_ms: 600_000,
            current_price: 100_000.0,
            zone_distance_bps: 0.0,
            inside_zone: true,
            trade_flow_available: true,
            aggressive_buy_acceleration: Some(2.0),
            aggressive_sell_acceleration: Some(0.5),
            cvd_delta_60s: Some(1.0),
            price_change_60s_bps: Some(1.0),
            oi_change_pct: None,
            oi_age_ms: None,
            oi_is_stale: true,
            bid_change_pct_30s: Some(1.0),
            ask_change_pct_30s: Some(-1.0),
            depth_pressure: DepthPressure::BuyStrengthening,
        };
        let estimate = MonteCarloEstimateV1::ready(
            1,
            1_000,
            100_000.0,
            100_000.0,
            0.7,
            0.2,
            0.1,
            0.62,
            0.38,
            0.59,
            0.65,
            MonteCarloParameterSnapshotV1::default(),
        )
        .unwrap();

        let advice = estimate_probability_advice(&draft, &features, &estimate, 0.55).unwrap();

        assert_eq!(advice.structural_up_probability, 0.62);
        assert_eq!(advice.action, AdviceAction::FollowUp);
    }
}
