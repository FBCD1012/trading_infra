use anyhow::ensure;
use serde::{Deserialize, Serialize};

pub const PATH_STRUCTURE_SCHEMA_V1: &str = "ten_minute_path_structure.v1";
const TEN_MINUTES_MS: i64 = 600_000;
const MAX_PHASE_LAG_MS: i64 = 1_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PathStructurePhaseV1 {
    M2,
    M3,
}

impl PathStructurePhaseV1 {
    pub const fn elapsed_ms(self) -> i64 {
        match self {
            Self::M2 => 120_000,
            Self::M3 => 180_000,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PathStructureObservationV1 {
    pub schema_version: String,
    pub event_id: String,
    pub phase: PathStructurePhaseV1,
    pub window_start_ms: i64,
    pub target_settlement_ms: i64,
    pub observation_time_ms: i64,
    pub strike_price: f64,
    pub current_price: f64,
    pub signed_distance_to_strike_bps: f64,
    pub price_change_10s_bps: Option<f64>,
    pub price_change_30s_bps: Option<f64>,
    pub price_change_60s_bps: Option<f64>,
    pub price_change_120s_bps: Option<f64>,
    pub realized_volatility_bps: f64,
    pub jump_variation_bps: f64,
    pub aggressive_buy_notional: f64,
    pub aggressive_sell_notional: f64,
    pub aggressive_trade_imbalance: f64,
    pub trade_count: usize,
    pub trade_arrival_intensity: f64,
    pub consecutive_trade_direction: i32,
    pub largest_trade_signed_notional: f64,
    pub path_upper_bps: [f64; 3],
    pub path_lower_bps: [f64; 3],
    pub path_predicted_scale_bps: f64,
    pub volatility_regime: String,
    pub m2_to_current_price_change_bps: Option<f64>,
    pub m2_to_current_flow_change: Option<f64>,
    pub m2_to_current_scale_change_bps: Option<f64>,
    pub pricing_source_identity: String,
    pub path_source_identity: String,
    pub source_as_of_ms: i64,
    pub source_age_ms: i64,
    pub source_sequence_continuous: bool,
    pub source_coverage_ratio: f64,
    pub withheld_features: Vec<String>,
    pub config_hash: String,
    pub actionable: bool,
}

impl PathStructureObservationV1 {
    pub fn validate(&self) -> anyhow::Result<()> {
        let scheduled = self.window_start_ms + self.phase.elapsed_ms();
        ensure!(
            self.schema_version == PATH_STRUCTURE_SCHEMA_V1
                && !self.event_id.trim().is_empty()
                && self.window_start_ms >= 0
                && self.target_settlement_ms == self.window_start_ms + TEN_MINUTES_MS
                && self.observation_time_ms.abs_diff(scheduled) <= MAX_PHASE_LAG_MS as u64
                && self.observation_time_ms < self.target_settlement_ms
                && self.source_as_of_ms <= self.observation_time_ms
                && self.source_age_ms >= 0
                && !self.actionable,
            "invalid path structure observation identity or timing"
        );
        ensure!(
            positive(self.strike_price)
                && positive(self.current_price)
                && finite(self.signed_distance_to_strike_bps)
                && optional_finite(self.price_change_10s_bps)
                && optional_finite(self.price_change_30s_bps)
                && optional_finite(self.price_change_60s_bps)
                && optional_finite(self.price_change_120s_bps)
                && non_negative(self.realized_volatility_bps)
                && non_negative(self.jump_variation_bps)
                && non_negative(self.aggressive_buy_notional)
                && non_negative(self.aggressive_sell_notional)
                && finite(self.aggressive_trade_imbalance)
                && (-1.0..=1.0).contains(&self.aggressive_trade_imbalance)
                && non_negative(self.trade_arrival_intensity)
                && finite(self.largest_trade_signed_notional)
                && valid_quantiles(self.path_upper_bps)
                && valid_quantiles(self.path_lower_bps)
                && positive(self.path_predicted_scale_bps)
                && optional_finite(self.m2_to_current_price_change_bps)
                && optional_finite(self.m2_to_current_flow_change)
                && optional_finite(self.m2_to_current_scale_change_bps)
                && self.source_coverage_ratio.is_finite()
                && (0.0..=1.0).contains(&self.source_coverage_ratio),
            "invalid path structure observation values"
        );
        ensure!(
            matches!(self.volatility_regime.as_str(), "low" | "medium" | "high")
                && !self.pricing_source_identity.trim().is_empty()
                && !self.path_source_identity.trim().is_empty()
                && !self.config_hash.trim().is_empty(),
            "invalid path structure observation provenance"
        );
        if self.phase == PathStructurePhaseV1::M2 {
            ensure!(
                self.m2_to_current_price_change_bps.is_none()
                    && self.m2_to_current_flow_change.is_none()
                    && self.m2_to_current_scale_change_bps.is_none(),
                "M2 path structure observation cannot contain phase deltas"
            );
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PathStructureTrajectoryPointV1 {
    pub schema_version: String,
    pub event_id: String,
    pub phase: PathStructurePhaseV1,
    pub window_start_ms: i64,
    pub target_settlement_ms: i64,
    pub second_ms: i64,
    pub as_of_ms: i64,
    pub reference_price: f64,
    pub signed_distance_to_strike_bps: f64,
    pub aggressive_buy_notional: f64,
    pub aggressive_sell_notional: f64,
    pub trade_count: usize,
    pub max_trade_notional: f64,
    pub source_age_ms: i64,
    pub sequence_continuous: bool,
    pub valid: bool,
    pub actionable: bool,
}

impl PathStructureTrajectoryPointV1 {
    pub fn validate(&self) -> anyhow::Result<()> {
        ensure!(
            self.schema_version == PATH_STRUCTURE_SCHEMA_V1
                && !self.event_id.trim().is_empty()
                && self.target_settlement_ms == self.window_start_ms + TEN_MINUTES_MS
                && self.second_ms >= self.window_start_ms + self.phase.elapsed_ms()
                && self.second_ms <= self.target_settlement_ms
                && self.as_of_ms <= self.second_ms
                && self.source_age_ms >= 0
                && positive(self.reference_price)
                && finite(self.signed_distance_to_strike_bps)
                && non_negative(self.aggressive_buy_notional)
                && non_negative(self.aggressive_sell_notional)
                && non_negative(self.max_trade_notional)
                && !self.actionable,
            "invalid path structure trajectory point"
        );
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PathStructureLabelPolicyV1 {
    pub schema_version: String,
    pub touch_threshold_bps: f64,
    pub reclaim_threshold_bps: f64,
    pub flat_threshold_bps: f64,
    pub minimum_coverage_ratio: f64,
    pub maximum_gap_ms: i64,
    pub policy_hash: String,
}

impl Default for PathStructureLabelPolicyV1 {
    fn default() -> Self {
        Self {
            schema_version: PATH_STRUCTURE_SCHEMA_V1.into(),
            touch_threshold_bps: 5.0,
            reclaim_threshold_bps: 1.0,
            flat_threshold_bps: 0.1,
            minimum_coverage_ratio: 0.95,
            maximum_gap_ms: 2_000,
            policy_hash: "path-structure-label-policy-v1-default".into(),
        }
    }
}

impl PathStructureLabelPolicyV1 {
    pub fn validate(&self) -> anyhow::Result<()> {
        ensure!(
            self.schema_version == PATH_STRUCTURE_SCHEMA_V1
                && positive(self.touch_threshold_bps)
                && non_negative(self.reclaim_threshold_bps)
                && non_negative(self.flat_threshold_bps)
                && self.minimum_coverage_ratio.is_finite()
                && (0.0..=1.0).contains(&self.minimum_coverage_ratio)
                && self.maximum_gap_ms >= 1_000
                && !self.policy_hash.trim().is_empty(),
            "invalid path structure label policy"
        );
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PathStructureFirstTouchV1 {
    Upper,
    Lower,
    Tie,
    None,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PathStructureClassV1 {
    OneSidedUp,
    OneSidedDown,
    TwoSided,
    SpikeReclaim,
    NoCross,
    RepeatedCross,
    Unavailable,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PathStructureSettlementV1 {
    pub schema_version: String,
    pub event_id: String,
    pub phase: PathStructurePhaseV1,
    pub window_start_ms: i64,
    pub target_settlement_ms: i64,
    pub label_policy: PathStructureLabelPolicyV1,
    pub first_touch_side: PathStructureFirstTouchV1,
    pub strike_crossed: bool,
    pub strike_cross_count: usize,
    pub cross_then_reclaim: bool,
    pub max_upper_excursion_bps: Option<f64>,
    pub max_lower_excursion_bps: Option<f64>,
    pub time_to_upper_touch_ms: Option<i64>,
    pub time_to_lower_touch_ms: Option<i64>,
    pub time_to_strike_cross_ms: Option<i64>,
    pub settled_up: Option<bool>,
    pub flat: bool,
    pub path_class: PathStructureClassV1,
    pub trajectory_coverage_ratio: f64,
    pub maximum_gap_ms: i64,
    pub trainable: bool,
    pub unavailable_reason: Option<String>,
    pub actionable: bool,
}

impl PathStructureSettlementV1 {
    pub fn unavailable(
        event_id: String,
        phase: PathStructurePhaseV1,
        window_start_ms: i64,
        target_settlement_ms: i64,
        label_policy: PathStructureLabelPolicyV1,
        reason: String,
    ) -> Self {
        Self {
            schema_version: PATH_STRUCTURE_SCHEMA_V1.into(),
            event_id,
            phase,
            window_start_ms,
            target_settlement_ms,
            label_policy,
            first_touch_side: PathStructureFirstTouchV1::None,
            strike_crossed: false,
            strike_cross_count: 0,
            cross_then_reclaim: false,
            max_upper_excursion_bps: None,
            max_lower_excursion_bps: None,
            time_to_upper_touch_ms: None,
            time_to_lower_touch_ms: None,
            time_to_strike_cross_ms: None,
            settled_up: None,
            flat: false,
            path_class: PathStructureClassV1::Unavailable,
            trajectory_coverage_ratio: 0.0,
            maximum_gap_ms: 0,
            trainable: false,
            unavailable_reason: Some(reason),
            actionable: false,
        }
    }

    pub fn validate(&self) -> anyhow::Result<()> {
        self.label_policy.validate()?;
        ensure!(
            self.schema_version == PATH_STRUCTURE_SCHEMA_V1
                && !self.event_id.trim().is_empty()
                && self.target_settlement_ms == self.window_start_ms + TEN_MINUTES_MS
                && self.trajectory_coverage_ratio.is_finite()
                && (0.0..=1.0).contains(&self.trajectory_coverage_ratio)
                && self.maximum_gap_ms >= 0
                && !self.actionable,
            "invalid path structure settlement"
        );
        if self.trainable {
            ensure!(
                self.path_class != PathStructureClassV1::Unavailable
                    && self.settled_up.is_some()
                    && self.unavailable_reason.is_none()
                    && self.max_upper_excursion_bps.is_some()
                    && self.max_lower_excursion_bps.is_some(),
                "trainable path structure settlement is incomplete"
            );
        } else {
            ensure!(
                self.path_class == PathStructureClassV1::Unavailable
                    && self
                        .unavailable_reason
                        .as_ref()
                        .is_some_and(|v| !v.is_empty()),
                "unavailable path structure settlement lacks reason"
            );
        }
        Ok(())
    }
}

pub fn derive_path_structure_labels(
    observation: &PathStructureObservationV1,
    points: &[PathStructureTrajectoryPointV1],
    policy: &PathStructureLabelPolicyV1,
) -> anyhow::Result<PathStructureSettlementV1> {
    observation.validate()?;
    policy.validate()?;
    ensure!(!points.is_empty(), "path structure trajectory is empty");
    for point in points {
        point.validate()?;
        ensure!(
            point.event_id == observation.event_id
                && point.phase == observation.phase
                && point.window_start_ms == observation.window_start_ms
                && point.target_settlement_ms == observation.target_settlement_ms,
            "path structure trajectory identity mismatch"
        );
    }
    ensure!(
        points
            .windows(2)
            .all(|pair| pair[0].second_ms < pair[1].second_ms),
        "path structure trajectory is not strictly ordered"
    );

    let expected_points = ((observation.target_settlement_ms - observation.observation_time_ms)
        / 1_000)
        .max(1) as usize;
    let valid_points = points
        .iter()
        .filter(|point| point.valid && point.sequence_continuous)
        .collect::<Vec<_>>();
    let coverage = (valid_points.len() as f64 / expected_points as f64).min(1.0);
    let maximum_gap_ms = points
        .windows(2)
        .map(|pair| pair[1].second_ms - pair[0].second_ms)
        .max()
        .unwrap_or(0);
    if valid_points.len() != points.len() {
        return unavailable(
            observation,
            policy,
            coverage,
            maximum_gap_ms,
            "trajectory_contains_invalid_source_point",
        );
    }
    if coverage < policy.minimum_coverage_ratio {
        return unavailable(
            observation,
            policy,
            coverage,
            maximum_gap_ms,
            "trajectory_coverage_below_minimum",
        );
    }
    if maximum_gap_ms > policy.maximum_gap_ms {
        return unavailable(
            observation,
            policy,
            coverage,
            maximum_gap_ms,
            "trajectory_gap_above_maximum",
        );
    }

    let start_distance = observation.signed_distance_to_strike_bps;
    let mut upper_touch = None;
    let mut lower_touch = None;
    let mut maximum_distance = start_distance;
    let mut minimum_distance = start_distance;
    let mut previous_sign = sign_outside_flat(start_distance, policy.flat_threshold_bps);
    let initial_sign = previous_sign;
    let mut strike_cross_count = 0;
    let mut time_to_strike_cross_ms = None;
    for point in &valid_points {
        let distance = point.signed_distance_to_strike_bps;
        maximum_distance = maximum_distance.max(distance);
        minimum_distance = minimum_distance.min(distance);
        let excursion = distance - start_distance;
        if upper_touch.is_none() && excursion >= policy.touch_threshold_bps {
            upper_touch = Some(point.second_ms - observation.observation_time_ms);
        }
        if lower_touch.is_none() && excursion <= -policy.touch_threshold_bps {
            lower_touch = Some(point.second_ms - observation.observation_time_ms);
        }
        let sign = sign_outside_flat(distance, policy.flat_threshold_bps);
        if sign != 0 && previous_sign != 0 && sign != previous_sign {
            strike_cross_count += 1;
            time_to_strike_cross_ms
                .get_or_insert(point.second_ms - observation.observation_time_ms);
        }
        if sign != 0 {
            previous_sign = sign;
        }
    }
    let last = valid_points.last().expect("non-empty valid trajectory");
    let final_sign = sign_outside_flat(
        last.signed_distance_to_strike_bps,
        policy.flat_threshold_bps,
    );
    let flat = final_sign == 0;
    let settled_up = (!flat).then_some(final_sign > 0);
    let cross_then_reclaim =
        strike_cross_count >= 2 && initial_sign != 0 && final_sign == initial_sign;
    let first_touch_side = match (upper_touch, lower_touch) {
        (Some(upper), Some(lower)) if upper == lower => PathStructureFirstTouchV1::Tie,
        (Some(upper), Some(lower)) if upper < lower => PathStructureFirstTouchV1::Upper,
        (Some(_), Some(_)) => PathStructureFirstTouchV1::Lower,
        (Some(_), None) => PathStructureFirstTouchV1::Upper,
        (None, Some(_)) => PathStructureFirstTouchV1::Lower,
        (None, None) => PathStructureFirstTouchV1::None,
    };
    let touched_both = upper_touch.is_some() && lower_touch.is_some();
    let path_class = if strike_cross_count >= 2 && touched_both {
        PathStructureClassV1::RepeatedCross
    } else if cross_then_reclaim {
        PathStructureClassV1::SpikeReclaim
    } else if touched_both {
        PathStructureClassV1::TwoSided
    } else if upper_touch.is_some() {
        PathStructureClassV1::OneSidedUp
    } else if lower_touch.is_some() {
        PathStructureClassV1::OneSidedDown
    } else {
        PathStructureClassV1::NoCross
    };
    let result = PathStructureSettlementV1 {
        schema_version: PATH_STRUCTURE_SCHEMA_V1.into(),
        event_id: observation.event_id.clone(),
        phase: observation.phase,
        window_start_ms: observation.window_start_ms,
        target_settlement_ms: observation.target_settlement_ms,
        label_policy: policy.clone(),
        first_touch_side,
        strike_crossed: strike_cross_count > 0,
        strike_cross_count,
        cross_then_reclaim,
        max_upper_excursion_bps: Some((maximum_distance - start_distance).max(0.0)),
        max_lower_excursion_bps: Some((start_distance - minimum_distance).max(0.0)),
        time_to_upper_touch_ms: upper_touch,
        time_to_lower_touch_ms: lower_touch,
        time_to_strike_cross_ms,
        settled_up,
        flat,
        path_class,
        trajectory_coverage_ratio: coverage,
        maximum_gap_ms,
        trainable: true,
        unavailable_reason: None,
        actionable: false,
    };
    result.validate()?;
    Ok(result)
}

fn unavailable(
    observation: &PathStructureObservationV1,
    policy: &PathStructureLabelPolicyV1,
    coverage: f64,
    maximum_gap_ms: i64,
    reason: &str,
) -> anyhow::Result<PathStructureSettlementV1> {
    let mut result = PathStructureSettlementV1::unavailable(
        observation.event_id.clone(),
        observation.phase,
        observation.window_start_ms,
        observation.target_settlement_ms,
        policy.clone(),
        reason.into(),
    );
    result.trajectory_coverage_ratio = coverage;
    result.maximum_gap_ms = maximum_gap_ms;
    result.validate()?;
    Ok(result)
}

fn sign_outside_flat(value: f64, flat_threshold_bps: f64) -> i8 {
    if value > flat_threshold_bps {
        1
    } else if value < -flat_threshold_bps {
        -1
    } else {
        0
    }
}

fn finite(value: f64) -> bool {
    value.is_finite()
}

fn positive(value: f64) -> bool {
    value.is_finite() && value > 0.0
}

fn non_negative(value: f64) -> bool {
    value.is_finite() && value >= 0.0
}

fn optional_finite(value: Option<f64>) -> bool {
    value.is_none_or(f64::is_finite)
}

fn valid_quantiles(values: [f64; 3]) -> bool {
    values.iter().all(|value| non_negative(*value))
        && values[0] <= values[1]
        && values[1] <= values[2]
}
