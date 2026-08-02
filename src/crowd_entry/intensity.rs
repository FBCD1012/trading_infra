use serde::{Deserialize, Serialize};

use crate::{
    crowd_entry::{features::ZoneFeaturesV1, forecast::IntentScores},
    liquidity::domain::types::DepthPressure,
};

pub const INTENSITY_VERSION: &str = "crowd_entry_intensity.v1";
pub const INTENSITY_V2_VERSION: &str = "crowd_entry_intensity.v2";
pub const MIN_REMAINING_WINDOW_MS: i64 = 5_000;

const ZONE_PROXIMITY_POINTS: u8 = 20;
const FLOW_ACCELERATION_POINTS: u8 = 30;
const CVD_DIRECTION_POINTS: u8 = 15;
const PRICE_DIRECTION_POINTS: u8 = 10;
const OI_EXPANSION_POINTS: u8 = 15;
const LIQUIDITY_WITHDRAWAL_POINTS: u8 = 25;
const DEPTH_PRESSURE_POINTS: u8 = 20;
const FLOW_ACCELERATION_THRESHOLD: f64 = 1.25;
const V2_FLOW_ACCELERATION_POINTS: u8 = 45;
const V2_CVD_DIRECTION_POINTS: u8 = 35;
const V2_OI_EXPANSION_POINTS: u8 = 20;
pub(crate) const PRICE_CHANGE_THRESHOLD_BPS: f64 = 1.0;
const OI_EXPANSION_THRESHOLD_PCT: f64 = 0.01;
pub(crate) const WITHDRAWAL_THRESHOLD_PCT: f64 = -5.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum IntentDisposition {
    Long,
    Short,
    Conflict,
    None,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IntentReason {
    PriceInsideZone,
    AggressiveBuyAcceleration,
    AggressiveSellAcceleration,
    PositiveCvd,
    NegativeCvd,
    PositivePriceDisplacement,
    NegativePriceDisplacement,
    OpenInterestExpansion,
    AskLiquidityWithdrawal,
    BidLiquidityWithdrawal,
    BuyDepthPressure,
    SellDepthPressure,
}

impl IntentReason {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::PriceInsideZone => "price_inside_zone",
            Self::AggressiveBuyAcceleration => "aggressive_buy_acceleration",
            Self::AggressiveSellAcceleration => "aggressive_sell_acceleration",
            Self::PositiveCvd => "positive_cvd",
            Self::NegativeCvd => "negative_cvd",
            Self::PositivePriceDisplacement => "positive_price_displacement",
            Self::NegativePriceDisplacement => "negative_price_displacement",
            Self::OpenInterestExpansion => "open_interest_expansion",
            Self::AskLiquidityWithdrawal => "ask_liquidity_withdrawal",
            Self::BidLiquidityWithdrawal => "bid_liquidity_withdrawal",
            Self::BuyDepthPressure => "buy_depth_pressure",
            Self::SellDepthPressure => "sell_depth_pressure",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScoreContribution {
    pub reason: IntentReason,
    pub points: u8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RegistrationBlocker {
    SnapshotStale,
    TradeFlowMissing,
    CurrentPriceInvalid,
    PriceOutsideZone,
    WindowEnding,
}

impl RegistrationBlocker {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::SnapshotStale => "snapshot_stale",
            Self::TradeFlowMissing => "trade_flow_missing",
            Self::CurrentPriceInvalid => "current_price_invalid",
            Self::PriceOutsideZone => "price_outside_zone",
            Self::WindowEnding => "window_ending",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IntentAssessment {
    pub intensity_version: String,
    pub disposition: IntentDisposition,
    pub scores: IntentScores,
    pub long_contributions: Vec<ScoreContribution>,
    pub short_contributions: Vec<ScoreContribution>,
    pub blockers: Vec<RegistrationBlocker>,
    pub registration_eligible: bool,
}

pub fn score_intent(
    features: &ZoneFeaturesV1,
    registration_score: u8,
    conflict_gap: u8,
) -> IntentAssessment {
    let mut long = Vec::new();
    let mut short = Vec::new();

    if features.inside_zone {
        contribute(
            &mut long,
            IntentReason::PriceInsideZone,
            ZONE_PROXIMITY_POINTS,
        );
        contribute(
            &mut short,
            IntentReason::PriceInsideZone,
            ZONE_PROXIMITY_POINTS,
        );
    }
    if features
        .aggressive_buy_acceleration
        .is_some_and(|value| value >= FLOW_ACCELERATION_THRESHOLD)
    {
        contribute(
            &mut long,
            IntentReason::AggressiveBuyAcceleration,
            FLOW_ACCELERATION_POINTS,
        );
    }
    if features
        .aggressive_sell_acceleration
        .is_some_and(|value| value >= FLOW_ACCELERATION_THRESHOLD)
    {
        contribute(
            &mut short,
            IntentReason::AggressiveSellAcceleration,
            FLOW_ACCELERATION_POINTS,
        );
    }
    if features.cvd_delta_60s.is_some_and(|value| value > 0.0) {
        contribute(&mut long, IntentReason::PositiveCvd, CVD_DIRECTION_POINTS);
    } else if features.cvd_delta_60s.is_some_and(|value| value < 0.0) {
        contribute(&mut short, IntentReason::NegativeCvd, CVD_DIRECTION_POINTS);
    }
    if features
        .price_change_60s_bps
        .is_some_and(|value| value >= PRICE_CHANGE_THRESHOLD_BPS)
    {
        contribute(
            &mut long,
            IntentReason::PositivePriceDisplacement,
            PRICE_DIRECTION_POINTS,
        );
    } else if features
        .price_change_60s_bps
        .is_some_and(|value| value <= -PRICE_CHANGE_THRESHOLD_BPS)
    {
        contribute(
            &mut short,
            IntentReason::NegativePriceDisplacement,
            PRICE_DIRECTION_POINTS,
        );
    }
    if features
        .oi_change_pct
        .is_some_and(|value| value >= OI_EXPANSION_THRESHOLD_PCT)
    {
        if features.cvd_delta_60s.is_some_and(|value| value > 0.0) {
            contribute(
                &mut long,
                IntentReason::OpenInterestExpansion,
                OI_EXPANSION_POINTS,
            );
        } else if features.cvd_delta_60s.is_some_and(|value| value < 0.0) {
            contribute(
                &mut short,
                IntentReason::OpenInterestExpansion,
                OI_EXPANSION_POINTS,
            );
        }
    }
    if features
        .ask_change_pct_30s
        .is_some_and(|value| value <= WITHDRAWAL_THRESHOLD_PCT)
    {
        contribute(
            &mut long,
            IntentReason::AskLiquidityWithdrawal,
            LIQUIDITY_WITHDRAWAL_POINTS,
        );
    }
    if features
        .bid_change_pct_30s
        .is_some_and(|value| value <= WITHDRAWAL_THRESHOLD_PCT)
    {
        contribute(
            &mut short,
            IntentReason::BidLiquidityWithdrawal,
            LIQUIDITY_WITHDRAWAL_POINTS,
        );
    }
    match features.depth_pressure {
        DepthPressure::BuyStrengthening => contribute(
            &mut long,
            IntentReason::BuyDepthPressure,
            DEPTH_PRESSURE_POINTS,
        ),
        DepthPressure::SellStrengthening => contribute(
            &mut short,
            IntentReason::SellDepthPressure,
            DEPTH_PRESSURE_POINTS,
        ),
        DepthPressure::Mixed | DepthPressure::Unavailable => {}
    }

    let scores = IntentScores {
        long: contribution_total(&long),
        short: contribution_total(&short),
    };
    let disposition = disposition(scores, registration_score, conflict_gap);
    let blockers = registration_blockers(features);
    let registration_eligible = blockers.is_empty()
        && matches!(
            disposition,
            IntentDisposition::Long | IntentDisposition::Short
        );

    IntentAssessment {
        intensity_version: INTENSITY_VERSION.to_owned(),
        disposition,
        scores,
        long_contributions: long,
        short_contributions: short,
        blockers,
        registration_eligible,
    }
}

pub fn score_crowd_intent_v2(
    features: &ZoneFeaturesV1,
    registration_score: u8,
    conflict_gap: u8,
) -> IntentAssessment {
    let mut long = Vec::new();
    let mut short = Vec::new();

    if features
        .aggressive_buy_acceleration
        .is_some_and(|value| value >= FLOW_ACCELERATION_THRESHOLD)
    {
        contribute(
            &mut long,
            IntentReason::AggressiveBuyAcceleration,
            V2_FLOW_ACCELERATION_POINTS,
        );
    }
    if features
        .aggressive_sell_acceleration
        .is_some_and(|value| value >= FLOW_ACCELERATION_THRESHOLD)
    {
        contribute(
            &mut short,
            IntentReason::AggressiveSellAcceleration,
            V2_FLOW_ACCELERATION_POINTS,
        );
    }
    if features.cvd_delta_60s.is_some_and(|value| value > 0.0) {
        contribute(
            &mut long,
            IntentReason::PositiveCvd,
            V2_CVD_DIRECTION_POINTS,
        );
    } else if features.cvd_delta_60s.is_some_and(|value| value < 0.0) {
        contribute(
            &mut short,
            IntentReason::NegativeCvd,
            V2_CVD_DIRECTION_POINTS,
        );
    }
    if features
        .oi_change_pct
        .is_some_and(|value| value >= OI_EXPANSION_THRESHOLD_PCT)
    {
        if features.cvd_delta_60s.is_some_and(|value| value > 0.0) {
            contribute(
                &mut long,
                IntentReason::OpenInterestExpansion,
                V2_OI_EXPANSION_POINTS,
            );
        } else if features.cvd_delta_60s.is_some_and(|value| value < 0.0) {
            contribute(
                &mut short,
                IntentReason::OpenInterestExpansion,
                V2_OI_EXPANSION_POINTS,
            );
        }
    }

    let scores = IntentScores {
        long: contribution_total(&long),
        short: contribution_total(&short),
    };
    let disposition = disposition(scores, registration_score, conflict_gap);
    let blockers = registration_blockers(features);
    let registration_eligible = blockers.is_empty()
        && matches!(
            disposition,
            IntentDisposition::Long | IntentDisposition::Short
        );

    IntentAssessment {
        intensity_version: INTENSITY_V2_VERSION.to_owned(),
        disposition,
        scores,
        long_contributions: long,
        short_contributions: short,
        blockers,
        registration_eligible,
    }
}

fn contribute(items: &mut Vec<ScoreContribution>, reason: IntentReason, points: u8) {
    items.push(ScoreContribution { reason, points });
}

fn contribution_total(items: &[ScoreContribution]) -> u8 {
    items
        .iter()
        .map(|item| u16::from(item.points))
        .sum::<u16>()
        .min(100) as u8
}

fn disposition(scores: IntentScores, threshold: u8, conflict_gap: u8) -> IntentDisposition {
    let long_strong = scores.long >= threshold;
    let short_strong = scores.short >= threshold;
    if long_strong && short_strong && scores.long.abs_diff(scores.short) <= conflict_gap {
        IntentDisposition::Conflict
    } else if long_strong && (!short_strong || scores.long > scores.short) {
        IntentDisposition::Long
    } else if short_strong {
        IntentDisposition::Short
    } else {
        IntentDisposition::None
    }
}

fn registration_blockers(features: &ZoneFeaturesV1) -> Vec<RegistrationBlocker> {
    let mut blockers = Vec::new();
    if features.snapshot_age_ms > features.max_snapshot_age_ms {
        blockers.push(RegistrationBlocker::SnapshotStale);
    }
    if !features.trade_flow_available {
        blockers.push(RegistrationBlocker::TradeFlowMissing);
    }
    if !features.current_price.is_finite() || features.current_price <= 0.0 {
        blockers.push(RegistrationBlocker::CurrentPriceInvalid);
    }
    if !features.inside_zone {
        blockers.push(RegistrationBlocker::PriceOutsideZone);
    }
    if features.remaining_window_ms <= MIN_REMAINING_WINDOW_MS {
        blockers.push(RegistrationBlocker::WindowEnding);
    }
    blockers
}

#[cfg(test)]
mod tests {
    use crate::{
        crowd_entry::{
            features::ZoneFeaturesV1,
            intensity::{
                INTENSITY_V2_VERSION, IntentDisposition, IntentReason, score_crowd_intent_v2,
                score_intent,
            },
        },
        liquidity::domain::types::DepthPressure,
    };

    fn base_features() -> ZoneFeaturesV1 {
        ZoneFeaturesV1 {
            observed_at_ms: 1_650_000,
            snapshot_age_ms: 500,
            max_snapshot_age_ms: 2_000,
            remaining_window_ms: 150_000,
            current_price: 100_000.0,
            zone_distance_bps: 0.0,
            inside_zone: true,
            trade_flow_available: true,
            aggressive_buy_acceleration: Some(2.0),
            aggressive_sell_acceleration: Some(1.0),
            cvd_delta_60s: Some(30.0),
            price_change_60s_bps: Some(4.0),
            oi_change_pct: Some(0.2),
            oi_age_ms: Some(1_000),
            oi_is_stale: false,
            bid_change_pct_30s: Some(2.0),
            ask_change_pct_30s: Some(-12.0),
            depth_pressure: DepthPressure::BuyStrengthening,
        }
    }

    #[test]
    fn aggressive_buys_rising_oi_and_ask_withdrawal_raise_long_score() {
        let assessment = score_intent(&base_features(), 70, 8);

        assert_eq!(assessment.disposition, IntentDisposition::Long);
        assert!(assessment.scores.long >= 70);
        assert!(assessment.registration_eligible);
        assert!(assessment.long_contributions.iter().any(|item| {
            item.reason == IntentReason::AggressiveBuyAcceleration && item.points > 0
        }));
        assert!(
            assessment.long_contributions.iter().any(|item| {
                item.reason == IntentReason::OpenInterestExpansion && item.points > 0
            })
        );
        assert!(assessment.long_contributions.iter().any(|item| {
            item.reason == IntentReason::AskLiquidityWithdrawal && item.points > 0
        }));
    }

    #[test]
    fn aggressive_sells_rising_oi_and_bid_withdrawal_raise_short_score() {
        let mut features = base_features();
        features.aggressive_buy_acceleration = Some(0.8);
        features.aggressive_sell_acceleration = Some(2.0);
        features.cvd_delta_60s = Some(-30.0);
        features.price_change_60s_bps = Some(-4.0);
        features.bid_change_pct_30s = Some(-12.0);
        features.ask_change_pct_30s = Some(2.0);
        features.depth_pressure = DepthPressure::SellStrengthening;
        let assessment = score_intent(&features, 70, 8);

        assert_eq!(assessment.disposition, IntentDisposition::Short);
        assert!(assessment.scores.short >= 70);
        assert!(assessment.registration_eligible);
    }

    #[test]
    fn stale_oi_adds_no_open_interest_points() {
        let mut features = base_features();
        features.oi_change_pct = None;
        features.oi_is_stale = true;
        let assessment = score_intent(&features, 70, 8);

        assert!(
            !assessment
                .long_contributions
                .iter()
                .any(|item| item.reason == IntentReason::OpenInterestExpansion)
        );
        assert!(
            !assessment
                .short_contributions
                .iter()
                .any(|item| item.reason == IntentReason::OpenInterestExpansion)
        );
    }

    #[test]
    fn stale_liquidity_blocks_registration() {
        let mut features = base_features();
        features.snapshot_age_ms = 2_001;
        let assessment = score_intent(&features, 70, 8);

        assert!(!assessment.registration_eligible);
        assert!(
            assessment
                .blockers
                .iter()
                .any(|blocker| blocker.as_str() == "snapshot_stale")
        );
    }

    #[test]
    fn equal_strong_sides_are_a_conflict() {
        let mut features = base_features();
        features.aggressive_sell_acceleration = Some(2.0);
        features.cvd_delta_60s = Some(0.0);
        features.price_change_60s_bps = Some(0.0);
        features.oi_change_pct = None;
        features.bid_change_pct_30s = Some(-12.0);
        features.ask_change_pct_30s = Some(-12.0);
        features.depth_pressure = DepthPressure::Mixed;
        let assessment = score_intent(&features, 70, 8);

        assert_eq!(assessment.disposition, IntentDisposition::Conflict);
        assert!(!assessment.registration_eligible);
        assert!(assessment.scores.long >= 70);
        assert!(assessment.scores.short >= 70);
    }

    #[test]
    fn every_positive_score_has_an_auditable_reason_code() {
        let assessment = score_intent(&base_features(), 70, 8);
        let long_total: u16 = assessment
            .long_contributions
            .iter()
            .map(|item| u16::from(item.points))
            .sum();
        let short_total: u16 = assessment
            .short_contributions
            .iter()
            .map(|item| u16::from(item.points))
            .sum();

        assert_eq!(assessment.scores.long, long_total.min(100) as u8);
        assert_eq!(assessment.scores.short, short_total.min(100) as u8);
        assert!(
            assessment
                .long_contributions
                .iter()
                .all(|item| !item.reason.as_str().is_empty() && item.points > 0)
        );
    }

    #[test]
    fn v2_buy_acceleration_and_positive_cvd_register_without_oi() {
        let mut features = base_features();
        features.oi_change_pct = None;
        features.oi_is_stale = true;

        let assessment = score_crowd_intent_v2(&features, 70, 8);

        assert_eq!(assessment.intensity_version, INTENSITY_V2_VERSION);
        assert_eq!(assessment.disposition, IntentDisposition::Long);
        assert_eq!(assessment.scores.long, 80);
        assert_eq!(assessment.scores.short, 0);
        assert!(assessment.registration_eligible);
    }

    #[test]
    fn v2_sell_acceleration_and_negative_cvd_register_short() {
        let mut features = base_features();
        features.aggressive_buy_acceleration = Some(0.8);
        features.aggressive_sell_acceleration = Some(2.0);
        features.cvd_delta_60s = Some(-30.0);
        features.oi_change_pct = None;

        let assessment = score_crowd_intent_v2(&features, 70, 8);

        assert_eq!(assessment.disposition, IntentDisposition::Short);
        assert_eq!(assessment.scores.long, 0);
        assert_eq!(assessment.scores.short, 80);
    }

    #[test]
    fn v2_oi_expansion_raises_only_the_cvd_aligned_side() {
        let assessment = score_crowd_intent_v2(&base_features(), 70, 8);

        assert_eq!(assessment.scores.long, 100);
        assert!(assessment.long_contributions.iter().any(|item| {
            item.reason == IntentReason::OpenInterestExpansion && item.points == 20
        }));
    }

    #[test]
    fn v2_price_depth_and_withdrawal_cannot_change_crowd_side() {
        let baseline = score_crowd_intent_v2(&base_features(), 70, 8);
        let mut opposite_response = base_features();
        opposite_response.price_change_60s_bps = Some(-8.0);
        opposite_response.bid_change_pct_30s = Some(-20.0);
        opposite_response.ask_change_pct_30s = Some(10.0);
        opposite_response.depth_pressure = DepthPressure::SellStrengthening;

        let changed = score_crowd_intent_v2(&opposite_response, 70, 8);

        assert_eq!(changed.scores, baseline.scores);
        assert_eq!(changed.disposition, baseline.disposition);
        for contribution in changed
            .long_contributions
            .iter()
            .chain(&changed.short_contributions)
        {
            assert!(matches!(
                contribution.reason,
                IntentReason::AggressiveBuyAcceleration
                    | IntentReason::AggressiveSellAcceleration
                    | IntentReason::PositiveCvd
                    | IntentReason::NegativeCvd
                    | IntentReason::OpenInterestExpansion
            ));
        }
    }

    #[test]
    fn v2_two_accelerating_sides_without_cvd_do_not_register() {
        let mut features = base_features();
        features.aggressive_sell_acceleration = Some(2.0);
        features.cvd_delta_60s = Some(0.0);
        features.oi_change_pct = None;

        let assessment = score_crowd_intent_v2(&features, 70, 8);

        assert_eq!(assessment.scores.long, 45);
        assert_eq!(assessment.scores.short, 45);
        assert_eq!(assessment.disposition, IntentDisposition::None);
        assert!(!assessment.registration_eligible);
    }
}
