use anyhow::ensure;
use serde::{Deserialize, Serialize};

use crate::path_structure::{PathStructureClassV1, PathStructureFirstTouchV1};

pub const PATH_STRUCTURE_RAW_SCHEMA_V2: &str = "ten_minute_path_structure_raw.v2";
pub const PATH_STRUCTURE_RAW_COLLECTOR_PROTOCOL_V3: &str =
    "ten_minute_path_structure_raw_collector.v3";
pub const LEGACY_PATH_STRUCTURE_RAW_COLLECTOR_PROTOCOL: &str = "legacy-unversioned";
pub const LEGACY_PATH_STRUCTURE_RAW_COLLECTOR_BUILD_SHA: &str = "legacy-unversioned";
const TEN_MINUTES_MS: i64 = 600_000;

fn legacy_collector_protocol() -> String {
    LEGACY_PATH_STRUCTURE_RAW_COLLECTOR_PROTOCOL.into()
}

fn legacy_collector_build_sha() -> String {
    LEGACY_PATH_STRUCTURE_RAW_COLLECTOR_BUILD_SHA.into()
}

fn collector_identity_is_valid(protocol: &str, build_sha: &str) -> bool {
    (protocol == LEGACY_PATH_STRUCTURE_RAW_COLLECTOR_PROTOCOL
        && build_sha == LEGACY_PATH_STRUCTURE_RAW_COLLECTOR_BUILD_SHA)
        || (protocol == PATH_STRUCTURE_RAW_COLLECTOR_PROTOCOL_V3
            && build_sha.len() == 64
            && build_sha.bytes().all(|byte| byte.is_ascii_hexdigit()))
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PathStructureRawObservationV2 {
    pub schema_version: String,
    pub event_id: String,
    pub symbol: String,
    pub window_start_ms: i64,
    pub target_settlement_ms: i64,
    pub observation_time_ms: i64,
    pub strike_price: f64,
    pub source_as_of_ms: i64,
    pub source_age_ms: i64,
    pub source_sequence_continuous: bool,
    pub config_hash: String,
    #[serde(default = "legacy_collector_protocol")]
    pub collector_protocol: String,
    #[serde(default = "legacy_collector_build_sha")]
    pub collector_build_sha: String,
    pub actionable: bool,
}

impl PathStructureRawObservationV2 {
    pub fn validate(&self) -> anyhow::Result<()> {
        ensure!(
            self.schema_version == PATH_STRUCTURE_RAW_SCHEMA_V2
                && !self.event_id.trim().is_empty()
                && !self.symbol.trim().is_empty()
                && self.window_start_ms >= 0
                && self.target_settlement_ms == self.window_start_ms + TEN_MINUTES_MS
                && self.observation_time_ms == self.window_start_ms
                && self.source_as_of_ms <= self.observation_time_ms
                && self.source_age_ms >= 0
                && self.strike_price.is_finite()
                && self.strike_price > 0.0
                && !self.config_hash.trim().is_empty()
                && collector_identity_is_valid(&self.collector_protocol, &self.collector_build_sha,)
                && !self.actionable,
            "invalid raw path structure observation"
        );
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PathStructureRawTrajectoryPointV2 {
    pub schema_version: String,
    pub event_id: String,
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
    #[serde(default = "legacy_collector_protocol")]
    pub collector_protocol: String,
    #[serde(default = "legacy_collector_build_sha")]
    pub collector_build_sha: String,
    pub actionable: bool,
}

impl PathStructureRawTrajectoryPointV2 {
    pub fn validate(&self) -> anyhow::Result<()> {
        ensure!(
            self.schema_version == PATH_STRUCTURE_RAW_SCHEMA_V2
                && !self.event_id.trim().is_empty()
                && self.target_settlement_ms == self.window_start_ms + TEN_MINUTES_MS
                && self.second_ms >= self.window_start_ms
                && self.second_ms <= self.target_settlement_ms
                && self.as_of_ms <= self.second_ms
                && self.source_age_ms >= 0
                && self.reference_price.is_finite()
                && self.reference_price > 0.0
                && self.signed_distance_to_strike_bps.is_finite()
                && self.aggressive_buy_notional.is_finite()
                && self.aggressive_buy_notional >= 0.0
                && self.aggressive_sell_notional.is_finite()
                && self.aggressive_sell_notional >= 0.0
                && self.max_trade_notional.is_finite()
                && self.max_trade_notional >= 0.0
                && collector_identity_is_valid(&self.collector_protocol, &self.collector_build_sha,)
                && !self.actionable,
            "invalid raw path structure trajectory point"
        );
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PathStructureRawLabelPolicyV2 {
    pub schema_version: String,
    pub touch_threshold_bps: f64,
    pub flat_threshold_bps: f64,
    pub minimum_coverage_ratio: f64,
    pub maximum_gap_ms: i64,
    pub policy_hash: String,
}

impl Default for PathStructureRawLabelPolicyV2 {
    fn default() -> Self {
        Self {
            schema_version: PATH_STRUCTURE_RAW_SCHEMA_V2.into(),
            touch_threshold_bps: 5.0,
            flat_threshold_bps: 0.1,
            minimum_coverage_ratio: 0.95,
            maximum_gap_ms: 2_000,
            policy_hash: "path-structure-raw-label-policy-v2-default".into(),
        }
    }
}

impl PathStructureRawLabelPolicyV2 {
    pub fn validate(&self) -> anyhow::Result<()> {
        ensure!(
            self.schema_version == PATH_STRUCTURE_RAW_SCHEMA_V2
                && self.touch_threshold_bps.is_finite()
                && self.touch_threshold_bps > 0.0
                && self.flat_threshold_bps.is_finite()
                && self.flat_threshold_bps >= 0.0
                && self.minimum_coverage_ratio.is_finite()
                && (0.0..=1.0).contains(&self.minimum_coverage_ratio)
                && self.maximum_gap_ms >= 1_000
                && !self.policy_hash.trim().is_empty(),
            "invalid raw path structure label policy"
        );
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PathStructureRawSettlementV2 {
    pub schema_version: String,
    pub event_id: String,
    pub window_start_ms: i64,
    pub target_settlement_ms: i64,
    pub label_policy: PathStructureRawLabelPolicyV2,
    pub first_touch_side: PathStructureFirstTouchV1,
    pub strike_cross_count: usize,
    pub max_upper_excursion_bps: Option<f64>,
    pub max_lower_excursion_bps: Option<f64>,
    pub time_to_upper_touch_ms: Option<i64>,
    pub time_to_lower_touch_ms: Option<i64>,
    pub settled_up: Option<bool>,
    pub flat: bool,
    pub path_class: PathStructureClassV1,
    pub trajectory_coverage_ratio: f64,
    pub maximum_gap_ms: i64,
    pub trainable: bool,
    pub unavailable_reason: Option<String>,
    #[serde(default = "legacy_collector_protocol")]
    pub collector_protocol: String,
    #[serde(default = "legacy_collector_build_sha")]
    pub collector_build_sha: String,
    pub actionable: bool,
}

impl PathStructureRawSettlementV2 {
    pub fn unavailable(
        observation: &PathStructureRawObservationV2,
        policy: PathStructureRawLabelPolicyV2,
        reason: impl Into<String>,
    ) -> Self {
        Self {
            schema_version: PATH_STRUCTURE_RAW_SCHEMA_V2.into(),
            event_id: observation.event_id.clone(),
            window_start_ms: observation.window_start_ms,
            target_settlement_ms: observation.target_settlement_ms,
            label_policy: policy,
            first_touch_side: PathStructureFirstTouchV1::None,
            strike_cross_count: 0,
            max_upper_excursion_bps: None,
            max_lower_excursion_bps: None,
            time_to_upper_touch_ms: None,
            time_to_lower_touch_ms: None,
            settled_up: None,
            flat: false,
            path_class: PathStructureClassV1::Unavailable,
            trajectory_coverage_ratio: 0.0,
            maximum_gap_ms: 0,
            trainable: false,
            unavailable_reason: Some(reason.into()),
            collector_protocol: observation.collector_protocol.clone(),
            collector_build_sha: observation.collector_build_sha.clone(),
            actionable: false,
        }
    }
}

pub fn derive_raw_path_structure_labels(
    observation: &PathStructureRawObservationV2,
    points: &[PathStructureRawTrajectoryPointV2],
    policy: &PathStructureRawLabelPolicyV2,
) -> anyhow::Result<PathStructureRawSettlementV2> {
    observation.validate()?;
    policy.validate()?;
    ensure!(!points.is_empty(), "raw path structure trajectory is empty");
    for point in points {
        point.validate()?;
        ensure!(
            point.event_id == observation.event_id
                && point.window_start_ms == observation.window_start_ms
                && point.target_settlement_ms == observation.target_settlement_ms
                && point.collector_protocol == observation.collector_protocol
                && point.collector_build_sha == observation.collector_build_sha,
            "raw path structure trajectory identity mismatch"
        );
    }
    ensure!(
        points
            .windows(2)
            .all(|pair| pair[0].second_ms < pair[1].second_ms),
        "raw path structure trajectory is not strictly ordered"
    );
    let valid = points
        .iter()
        .filter(|point| point.valid && point.sequence_continuous)
        .collect::<Vec<_>>();
    let coverage = valid.len() as f64 / 600.0;
    let maximum_gap_ms = valid
        .windows(2)
        .map(|pair| pair[1].second_ms - pair[0].second_ms)
        .max()
        .unwrap_or(0);
    let boundaries_present = valid
        .first()
        .is_some_and(|point| point.second_ms == observation.window_start_ms)
        && valid
            .last()
            .is_some_and(|point| point.second_ms == observation.target_settlement_ms);
    if !boundaries_present {
        let mut unavailable = PathStructureRawSettlementV2::unavailable(
            observation,
            policy.clone(),
            "raw_trajectory_boundary_missing",
        );
        unavailable.trajectory_coverage_ratio = coverage.min(1.0);
        unavailable.maximum_gap_ms = maximum_gap_ms;
        return Ok(unavailable);
    }
    if coverage < policy.minimum_coverage_ratio || maximum_gap_ms > policy.maximum_gap_ms {
        let mut unavailable = PathStructureRawSettlementV2::unavailable(
            observation,
            policy.clone(),
            "raw_trajectory_quality_gate_failed",
        );
        unavailable.trajectory_coverage_ratio = coverage.min(1.0);
        unavailable.maximum_gap_ms = maximum_gap_ms;
        return Ok(unavailable);
    }

    let mut upper_touch = None;
    let mut lower_touch = None;
    let mut maximum = 0.0_f64;
    let mut minimum = 0.0_f64;
    let mut previous_sign = 0_i8;
    let mut cross_count = 0;
    for point in &valid {
        let distance = point.signed_distance_to_strike_bps;
        maximum = maximum.max(distance);
        minimum = minimum.min(distance);
        upper_touch.get_or_insert_with(|| {
            (distance >= policy.touch_threshold_bps)
                .then_some(point.second_ms - observation.window_start_ms)
                .unwrap_or(i64::MAX)
        });
        if upper_touch == Some(i64::MAX) {
            upper_touch = None;
        }
        lower_touch.get_or_insert_with(|| {
            (distance <= -policy.touch_threshold_bps)
                .then_some(point.second_ms - observation.window_start_ms)
                .unwrap_or(i64::MAX)
        });
        if lower_touch == Some(i64::MAX) {
            lower_touch = None;
        }
        let sign = if distance > policy.flat_threshold_bps {
            1
        } else if distance < -policy.flat_threshold_bps {
            -1
        } else {
            0
        };
        if sign != 0 && previous_sign != 0 && sign != previous_sign {
            cross_count += 1;
        }
        if sign != 0 {
            previous_sign = sign;
        }
    }
    let last = valid.last().expect("non-empty valid path");
    let flat = last.signed_distance_to_strike_bps.abs() <= policy.flat_threshold_bps;
    let settled_up = (!flat).then_some(last.signed_distance_to_strike_bps > 0.0);
    let first_touch_side = match (upper_touch, lower_touch) {
        (Some(up), Some(down)) if up == down => PathStructureFirstTouchV1::Tie,
        (Some(up), Some(down)) if up < down => PathStructureFirstTouchV1::Upper,
        (Some(_), Some(_)) => PathStructureFirstTouchV1::Lower,
        (Some(_), None) => PathStructureFirstTouchV1::Upper,
        (None, Some(_)) => PathStructureFirstTouchV1::Lower,
        (None, None) => PathStructureFirstTouchV1::None,
    };
    let path_class = match (upper_touch.is_some(), lower_touch.is_some(), cross_count) {
        (true, true, 2..) => PathStructureClassV1::RepeatedCross,
        (true, true, _) => PathStructureClassV1::TwoSided,
        (true, false, _) => PathStructureClassV1::OneSidedUp,
        (false, true, _) => PathStructureClassV1::OneSidedDown,
        _ => PathStructureClassV1::NoCross,
    };
    Ok(PathStructureRawSettlementV2 {
        schema_version: PATH_STRUCTURE_RAW_SCHEMA_V2.into(),
        event_id: observation.event_id.clone(),
        window_start_ms: observation.window_start_ms,
        target_settlement_ms: observation.target_settlement_ms,
        label_policy: policy.clone(),
        first_touch_side,
        strike_cross_count: cross_count,
        max_upper_excursion_bps: Some(maximum),
        max_lower_excursion_bps: Some(-minimum),
        time_to_upper_touch_ms: upper_touch,
        time_to_lower_touch_ms: lower_touch,
        settled_up,
        flat,
        path_class,
        trajectory_coverage_ratio: coverage.min(1.0),
        maximum_gap_ms,
        trainable: true,
        unavailable_reason: None,
        collector_protocol: observation.collector_protocol.clone(),
        collector_build_sha: observation.collector_build_sha.clone(),
        actionable: false,
    })
}
