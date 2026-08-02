use anyhow::ensure;
use serde::{Deserialize, Serialize};

use crate::{
    crowd_entry::{
        features::ZoneFeaturesV1,
        forecast::{ForecastDirection, ForecastDraft},
        intensity::{PRICE_CHANGE_THRESHOLD_BPS, WITHDRAWAL_THRESHOLD_PCT},
    },
    liquidity::domain::types::DepthPressure,
};

pub const ADVICE_VERSION: &str = "crowd_entry_structural_advice.v1";
pub const ADVICE_V2_VERSION: &str = "crowd_entry_structural_advice.v2";

const COMMON_ZONE_POINTS: u8 = 20;
const MAX_DIRECTIONAL_MARGIN: f64 = 80.0;
const BASE_DATA_QUALITY: f64 = 0.70;
const DEPTH_QUALITY_INCREMENT: f64 = 0.20;
const OI_QUALITY_INCREMENT: f64 = 0.10;
const PROBABILITY_SCALE: f64 = 0.30;
const MIN_STRUCTURAL_PROBABILITY: f64 = 0.20;
const MAX_STRUCTURAL_PROBABILITY: f64 = 0.80;
const DOWN_ADVICE_THRESHOLD: f64 = 0.43;
const UP_ADVICE_THRESHOLD: f64 = 0.57;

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

pub fn estimate_structural_advice(
    draft: &ForecastDraft,
    features: &ZoneFeaturesV1,
) -> anyhow::Result<StructuralAdviceV1> {
    estimate_structural_advice_with_version(draft, features, ADVICE_VERSION, false)
}

pub fn estimate_structural_advice_v2(
    draft: &ForecastDraft,
    features: &ZoneFeaturesV1,
) -> anyhow::Result<StructuralAdviceV1> {
    estimate_structural_advice_with_version(draft, features, ADVICE_V2_VERSION, true)
}

fn estimate_structural_advice_with_version(
    draft: &ForecastDraft,
    features: &ZoneFeaturesV1,
    advice_version: &str,
    use_independent_intent_score: bool,
) -> anyhow::Result<StructuralAdviceV1> {
    ensure!(
        features.inside_zone,
        "structural advice requires price inside zone"
    );
    ensure!(
        features.trade_flow_available,
        "structural advice requires trade flow"
    );
    ensure!(
        features.current_price.is_finite() && features.current_price > 0.0,
        "structural advice requires a valid current price"
    );

    let crowd_strength = if use_independent_intent_score {
        (f64::from(draft.scores.long.abs_diff(draft.scores.short)) / 100.0).clamp(0.0, 1.0)
    } else {
        let long_directional = draft.scores.long.saturating_sub(COMMON_ZONE_POINTS);
        let short_directional = draft.scores.short.saturating_sub(COMMON_ZONE_POINTS);
        (f64::from(long_directional.abs_diff(short_directional)) / MAX_DIRECTIONAL_MARGIN)
            .clamp(0.0, 1.0)
    };

    let price_response = features.price_change_60s_bps.map_or(0.0, |change| {
        if change >= PRICE_CHANGE_THRESHOLD_BPS {
            1.0
        } else if change <= -PRICE_CHANGE_THRESHOLD_BPS {
            -1.0
        } else {
            0.0
        }
    });
    let depth_pressure_response = match features.depth_pressure {
        DepthPressure::BuyStrengthening => 1.0,
        DepthPressure::SellStrengthening => -1.0,
        DepthPressure::Mixed | DepthPressure::Unavailable => 0.0,
    };
    let ask_withdrawal = features
        .ask_change_pct_30s
        .is_some_and(|change| change <= WITHDRAWAL_THRESHOLD_PCT);
    let bid_withdrawal = features
        .bid_change_pct_30s
        .is_some_and(|change| change <= WITHDRAWAL_THRESHOLD_PCT);
    let withdrawal_response = match (ask_withdrawal, bid_withdrawal) {
        (true, false) => 1.0,
        (false, true) => -1.0,
        (true, true) | (false, false) => 0.0,
    };
    let market_response =
        0.50 * price_response + 0.30 * depth_pressure_response + 0.20 * withdrawal_response;

    let depth_available = features.bid_change_pct_30s.is_some()
        && features.ask_change_pct_30s.is_some()
        && !matches!(features.depth_pressure, DepthPressure::Unavailable);
    let oi_available = features.oi_change_pct.is_some() && !features.oi_is_stale;
    let data_quality = BASE_DATA_QUALITY
        + if depth_available {
            DEPTH_QUALITY_INCREMENT
        } else {
            0.0
        }
        + if oi_available {
            OI_QUALITY_INCREMENT
        } else {
            0.0
        };

    let directional_strength = crowd_strength * market_response * data_quality;
    let structural_up_probability = (0.5 + PROBABILITY_SCALE * directional_strength)
        .clamp(MIN_STRUCTURAL_PROBABILITY, MAX_STRUCTURAL_PROBABILITY);
    let structural_down_probability = 1.0 - structural_up_probability;
    let (action, recommended_direction) =
        recommendation(draft.direction, structural_up_probability);

    let mut reason_codes = Vec::new();
    push_response_reason(&mut reason_codes, price_response, "price_up", "price_down");
    push_response_reason(
        &mut reason_codes,
        depth_pressure_response,
        "buy_depth_strengthening",
        "sell_depth_strengthening",
    );
    push_response_reason(
        &mut reason_codes,
        withdrawal_response,
        "ask_liquidity_withdrawal",
        "bid_liquidity_withdrawal",
    );
    if reason_codes.is_empty() {
        reason_codes.push("response_neutral".to_owned());
    }
    let mut missing_data_codes = Vec::new();
    if !depth_available {
        missing_data_codes.push("depth".to_owned());
    }
    if !oi_available {
        missing_data_codes.push("oi".to_owned());
    }

    Ok(StructuralAdviceV1 {
        advice_version: advice_version.to_owned(),
        forecast_id: draft.forecast_id.as_str().to_owned(),
        zone_id: draft.zone_id.as_str().to_owned(),
        signal_ts_ms: draft.signal_ts_ms,
        target_ts_ms: draft.target_ts_ms,
        crowd_direction: draft.direction,
        crowd_strength,
        price_response,
        depth_pressure_response,
        withdrawal_response,
        market_response,
        data_quality,
        structural_up_probability,
        structural_down_probability,
        calibrated: false,
        action,
        recommended_direction,
        reason_codes,
        missing_data_codes,
    })
}

fn recommendation(
    crowd_direction: ForecastDirection,
    structural_up_probability: f64,
) -> (AdviceAction, Option<EventContractDirection>) {
    if structural_up_probability > UP_ADVICE_THRESHOLD {
        let action = match crowd_direction {
            ForecastDirection::Long => AdviceAction::FollowUp,
            ForecastDirection::Short => AdviceAction::FadeUp,
        };
        (action, Some(EventContractDirection::Up))
    } else if structural_up_probability < DOWN_ADVICE_THRESHOLD {
        let action = match crowd_direction {
            ForecastDirection::Long => AdviceAction::FadeDown,
            ForecastDirection::Short => AdviceAction::FollowDown,
        };
        (action, Some(EventContractDirection::Down))
    } else {
        (AdviceAction::Observe, None)
    }
}

fn push_response_reason(reasons: &mut Vec<String>, response: f64, positive: &str, negative: &str) {
    if response > 0.0 {
        reasons.push(positive.to_owned());
    } else if response < 0.0 {
        reasons.push(negative.to_owned());
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        crowd_entry::{
            advice::{AdviceAction, EventContractDirection, estimate_structural_advice},
            features::ZoneFeaturesV1,
            forecast::{
                ForecastDirection, ForecastDraft, ForecastId, IntentScores, ZoneBand, ZoneId,
                ZoneSource,
            },
        },
        liquidity::domain::types::DepthPressure,
    };

    fn draft(crowd_direction: ForecastDirection, long_score: u8, short_score: u8) -> ForecastDraft {
        let zone = ZoneBand::normalized(100_000.0, 5.0).unwrap();
        let zone_id = ZoneId::new(1_200_000, zone, ZoneSource::Round).unwrap();
        ForecastDraft {
            forecast_id: ForecastId::new(&zone_id, crowd_direction),
            zone_id,
            zone,
            sources: vec![ZoneSource::Round, ZoneSource::VolumePoc],
            direction: crowd_direction,
            scores: IntentScores {
                long: long_score,
                short: short_score,
            },
            signal_ts_ms: 1_500_000,
            window_start_ms: 1_200_000,
            target_ts_ms: 1_800_000,
            entry_price: 100_000.0,
        }
    }

    fn bullish_features() -> ZoneFeaturesV1 {
        ZoneFeaturesV1 {
            observed_at_ms: 1_500_000,
            snapshot_age_ms: 20,
            max_snapshot_age_ms: 2_000,
            remaining_window_ms: 300_000,
            current_price: 100_000.0,
            zone_distance_bps: 0.0,
            inside_zone: true,
            trade_flow_available: true,
            aggressive_buy_acceleration: Some(2.0),
            aggressive_sell_acceleration: Some(0.5),
            cvd_delta_60s: Some(30.0),
            price_change_60s_bps: Some(3.2),
            oi_change_pct: Some(0.2),
            oi_age_ms: Some(4_000),
            oi_is_stale: false,
            bid_change_pct_30s: Some(5.0),
            ask_change_pct_30s: Some(-12.0),
            depth_pressure: DepthPressure::BuyStrengthening,
        }
    }

    fn bearish_features() -> ZoneFeaturesV1 {
        let mut features = bullish_features();
        features.aggressive_buy_acceleration = Some(0.5);
        features.aggressive_sell_acceleration = Some(2.0);
        features.cvd_delta_60s = Some(-30.0);
        features.price_change_60s_bps = Some(-3.2);
        features.bid_change_pct_30s = Some(-12.0);
        features.ask_change_pct_30s = Some(5.0);
        features.depth_pressure = DepthPressure::SellStrengthening;
        features
    }

    fn assert_close(actual: f64, expected: f64) {
        assert!(
            (actual - expected).abs() < 1e-12,
            "expected {expected}, got {actual}"
        );
    }

    #[test]
    fn long_crowd_with_bullish_response_follows_up() {
        let advice = estimate_structural_advice(
            &draft(ForecastDirection::Long, 90, 25),
            &bullish_features(),
        )
        .unwrap();

        assert_eq!(advice.action, AdviceAction::FollowUp);
        assert_eq!(
            advice.recommended_direction,
            Some(EventContractDirection::Up)
        );
    }

    #[test]
    fn short_crowd_with_bearish_response_follows_down() {
        let advice = estimate_structural_advice(
            &draft(ForecastDirection::Short, 25, 90),
            &bearish_features(),
        )
        .unwrap();

        assert_eq!(advice.action, AdviceAction::FollowDown);
        assert_eq!(
            advice.recommended_direction,
            Some(EventContractDirection::Down)
        );
    }

    #[test]
    fn long_crowd_with_bearish_response_fades_down() {
        let advice = estimate_structural_advice(
            &draft(ForecastDirection::Long, 90, 25),
            &bearish_features(),
        )
        .unwrap();

        assert_eq!(advice.action, AdviceAction::FadeDown);
        assert_eq!(
            advice.recommended_direction,
            Some(EventContractDirection::Down)
        );
    }

    #[test]
    fn short_crowd_with_bullish_response_fades_up() {
        let advice = estimate_structural_advice(
            &draft(ForecastDirection::Short, 25, 90),
            &bullish_features(),
        )
        .unwrap();

        assert_eq!(advice.action, AdviceAction::FadeUp);
        assert_eq!(
            advice.recommended_direction,
            Some(EventContractDirection::Up)
        );
    }

    #[test]
    fn neutral_response_observes_without_forcing_direction() {
        let mut features = bullish_features();
        features.price_change_60s_bps = Some(0.5);
        features.bid_change_pct_30s = Some(2.0);
        features.ask_change_pct_30s = Some(2.0);
        features.depth_pressure = DepthPressure::Mixed;

        let advice =
            estimate_structural_advice(&draft(ForecastDirection::Long, 90, 25), &features).unwrap();

        assert_eq!(advice.action, AdviceAction::Observe);
        assert_eq!(advice.recommended_direction, None);
        assert_close(advice.structural_up_probability, 0.5);
    }

    #[test]
    fn missing_oi_shrinks_probability_toward_half() {
        let with_oi = estimate_structural_advice(
            &draft(ForecastDirection::Long, 90, 25),
            &bullish_features(),
        )
        .unwrap();
        let mut missing_oi = bullish_features();
        missing_oi.oi_change_pct = None;
        missing_oi.oi_age_ms = None;
        let without_oi =
            estimate_structural_advice(&draft(ForecastDirection::Long, 90, 25), &missing_oi)
                .unwrap();

        assert_close(with_oi.data_quality, 1.0);
        assert_close(without_oi.data_quality, 0.9);
        assert!(
            (without_oi.structural_up_probability - 0.5).abs()
                < (with_oi.structural_up_probability - 0.5).abs()
        );
        assert!(without_oi.missing_data_codes.contains(&"oi".to_owned()));
    }

    #[test]
    fn unavailable_depth_removes_depth_quality_increment() {
        let mut features = bullish_features();
        features.bid_change_pct_30s = None;
        features.ask_change_pct_30s = None;
        features.depth_pressure = DepthPressure::Unavailable;

        let advice =
            estimate_structural_advice(&draft(ForecastDirection::Long, 90, 25), &features).unwrap();

        assert_close(advice.data_quality, 0.8);
        assert!(advice.missing_data_codes.contains(&"depth".to_owned()));
    }

    #[test]
    fn exact_example_is_seventy_one_point_nine_three_seven_five_percent_up() {
        let mut features = bullish_features();
        features.oi_change_pct = None;
        features.oi_age_ms = None;

        let advice =
            estimate_structural_advice(&draft(ForecastDirection::Long, 90, 25), &features).unwrap();

        assert_close(advice.crowd_strength, 0.8125);
        assert_close(advice.market_response, 1.0);
        assert_close(advice.data_quality, 0.9);
        assert_close(advice.structural_up_probability, 0.719375);
        assert_close(advice.structural_down_probability, 0.280625);
        assert!(!advice.calibrated);
    }

    #[test]
    fn structural_probability_is_bounded_to_twenty_and_eighty_percent() {
        let bullish = estimate_structural_advice(
            &draft(ForecastDirection::Long, 100, 20),
            &bullish_features(),
        )
        .unwrap();
        let bearish = estimate_structural_advice(
            &draft(ForecastDirection::Short, 20, 100),
            &bearish_features(),
        )
        .unwrap();

        assert_close(bullish.structural_up_probability, 0.8);
        assert_close(bearish.structural_up_probability, 0.2);
    }

    #[test]
    fn v2_long_crowd_with_opposite_market_response_reaches_fade_down() {
        let advice = super::estimate_structural_advice_v2(
            &draft(ForecastDirection::Long, 100, 0),
            &bearish_features(),
        )
        .unwrap();

        assert_eq!(advice.advice_version, super::ADVICE_V2_VERSION);
        assert_eq!(advice.crowd_strength, 1.0);
        assert_eq!(advice.action, AdviceAction::FadeDown);
        assert_eq!(
            advice.recommended_direction,
            Some(EventContractDirection::Down)
        );
    }

    #[test]
    fn v2_short_crowd_with_opposite_market_response_reaches_fade_up() {
        let advice = super::estimate_structural_advice_v2(
            &draft(ForecastDirection::Short, 0, 100),
            &bullish_features(),
        )
        .unwrap();

        assert_eq!(advice.crowd_strength, 1.0);
        assert_eq!(advice.action, AdviceAction::FadeUp);
        assert_eq!(
            advice.recommended_direction,
            Some(EventContractDirection::Up)
        );
    }
}
