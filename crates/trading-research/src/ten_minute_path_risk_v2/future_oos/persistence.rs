use std::{
    collections::BTreeSet,
    fs::File,
    io::{BufRead, BufReader},
    path::Path,
};

use anyhow::{ensure, Context};
use trading_core::path_risk_v2_features::{PathRiskV2ObservationFeaturesV1, PathRiskV2PhaseV1};
use trading_infra::storage::csv::parse_line;

use super::super::{PathRiskV2HistoricalVariation, PathRiskV2LiveInputV1, PathRiskV2Phase};
use super::PathRiskV2FutureSettlementV1;

const FEATURE_HEADER: &str = "record_id,schema_version,window_start_ms,phase,scheduled_observation_ms,target_settlement_ms,m0_remaining_volatility_bps,quality_status,blockers_json,features_json,actionable";
const SETTLEMENT_HEADER: &str = "record_id,schema_version,window_start_ms,phase,observation_time_ms,target_settlement_ms,settlement_time_ms,settlement_lag_ms,settlement_price,settlement_timely,quality_status,blockers_json,max_up_bps,max_down_bps,max_up_offset_ms,max_down_offset_ms,future_path_variation_json,actionable";

#[derive(Debug)]
pub(in crate::ten_minute_path_risk_v2) struct FeatureRecord {
    pub record_id: String,
    pub scheduled_observation_ms: i64,
    phase: PathRiskV2Phase,
    pub window_start_ms: i64,
    target_settlement_ms: i64,
    remaining_volatility_bps: f64,
    features: PathRiskV2ObservationFeaturesV1,
}

impl FeatureRecord {
    pub(in crate::ten_minute_path_risk_v2) fn live_input(
        &self,
    ) -> anyhow::Result<PathRiskV2LiveInputV1> {
        ensure!(
            !self.features.actionable,
            "actionable Path Risk V2 feature row"
        );
        Ok(PathRiskV2LiveInputV1 {
            event_cluster_id: self.record_id.clone(),
            phase: self.phase,
            window_start_ms: self.window_start_ms,
            observation_time_ms: self.features.observation_time_ms,
            target_settlement_ms: self.target_settlement_ms,
            current_price: self.features.current_price,
            remaining_volatility_bps: self.remaining_volatility_bps,
            price_change_bps: self.features.price_change_bps.clone(),
            variation_by_horizon_secs: self
                .features
                .variation_by_horizon_secs
                .iter()
                .map(|(horizon, value)| {
                    (
                        *horizon,
                        value.as_ref().map(|value| PathRiskV2HistoricalVariation {
                            realized_variance: value.realized_variance,
                            positive_semivariance: value.positive_semivariance,
                            negative_semivariance: value.negative_semivariance,
                            bipower_variation: value.bipower_variation,
                            jump_variation: value.jump_variation,
                            jump_ratio: value.jump_ratio,
                            realized_quarticity: value.realized_quarticity,
                            trade_count: value.trade_count,
                            aggressive_trade_imbalance: value.aggressive_trade_imbalance,
                            high_low_range_bps: value.high_low_range_bps,
                        }),
                    )
                })
                .collect(),
            volatility_of_volatility: self.features.volatility_of_volatility,
            trade_arrival_intensity_180s: self.features.trade_arrival_intensity_180s,
            aggressive_trade_imbalance_180s: self.features.aggressive_trade_imbalance_180s,
            high_low_range_180s_bps: self.features.high_low_range_180s_bps,
            actionable: false,
        })
    }
}

#[derive(Debug)]
pub(in crate::ten_minute_path_risk_v2) struct SettlementRecord {
    pub record_id: String,
    pub window_start_ms: i64,
    pub phase: PathRiskV2Phase,
    pub observation_time_ms: i64,
    pub target_settlement_ms: i64,
    pub value: PathRiskV2FutureSettlementV1,
}

pub(in crate::ten_minute_path_risk_v2) fn load_features(
    path: &Path,
) -> anyhow::Result<Vec<FeatureRecord>> {
    let rows = read_rows(path, FEATURE_HEADER)?;
    let mut records = Vec::new();
    let mut record_ids = BTreeSet::new();
    for fields in rows {
        ensure!(
            record_ids.insert(fields[0].clone()),
            "Path Risk V2 feature tape contains duplicate record_id {}",
            fields[0]
        );
        if fields[7] != "accepted" || fields[10] != "false" {
            continue;
        }
        let phase = parse_phase(&fields[3])?;
        let features: PathRiskV2ObservationFeaturesV1 =
            serde_json::from_str(&fields[9]).context("invalid Path Risk V2 feature JSON")?;
        ensure!(
            fields[1] == "path_risk_v2_feature_tape.v1",
            "unsupported Path Risk V2 feature schema"
        );
        let window_start_ms: i64 = fields[2].parse()?;
        let scheduled_observation_ms: i64 = fields[4].parse()?;
        let target_settlement_ms: i64 = fields[5].parse()?;
        let phase_label = if phase == PathRiskV2Phase::M2 {
            "m2"
        } else {
            "m3"
        };
        let elapsed_ms = if phase == PathRiskV2Phase::M2 {
            120_000
        } else {
            180_000
        };
        ensure!(
            fields[0] == format!("path-v2:{window_start_ms}:{phase_label}")
                && scheduled_observation_ms == window_start_ms + elapsed_ms
                && target_settlement_ms == window_start_ms + 600_000
                && features.observation_time_ms <= scheduled_observation_ms
                && features.source_coverage_end_ms == features.observation_time_ms,
            "Path Risk V2 feature identity mismatch for {}",
            fields[0]
        );
        let remaining_volatility_bps: f64 = fields[6].parse()?;
        ensure!(
            remaining_volatility_bps.is_finite() && remaining_volatility_bps > 0.0,
            "invalid Path Risk V2 remaining volatility"
        );
        records.push(FeatureRecord {
            record_id: fields[0].clone(),
            window_start_ms,
            phase,
            scheduled_observation_ms,
            target_settlement_ms,
            remaining_volatility_bps,
            features,
        });
    }
    Ok(records)
}

pub(in crate::ten_minute_path_risk_v2) fn load_settlements(
    path: &Path,
) -> anyhow::Result<Vec<SettlementRecord>> {
    let rows = read_rows(path, SETTLEMENT_HEADER)?;
    let mut records = Vec::new();
    let mut record_ids = BTreeSet::new();
    for fields in rows {
        ensure!(
            record_ids.insert(fields[0].clone()),
            "Path Risk V2 settlement tape contains duplicate record_id {}",
            fields[0]
        );
        if fields[9] != "true" || fields[10] != "accepted" || fields[17] != "false" {
            continue;
        }
        ensure!(
            fields[1] == "path_risk_v2_settlement_tape.v1",
            "unsupported Path Risk V2 settlement schema"
        );
        records.push(SettlementRecord {
            record_id: fields[0].clone(),
            window_start_ms: fields[2].parse()?,
            phase: parse_phase(&fields[3])?,
            observation_time_ms: fields[4].parse()?,
            target_settlement_ms: fields[5].parse()?,
            value: PathRiskV2FutureSettlementV1 {
                settlement_time_ms: fields[6].parse()?,
                settlement_lag_ms: fields[7].parse()?,
                max_up_bps: fields[12].parse()?,
                max_down_bps: fields[13].parse()?,
            },
        });
    }
    Ok(records)
}

fn read_rows(path: &Path, expected_header: &str) -> anyhow::Result<Vec<Vec<String>>> {
    let file = File::open(path).with_context(|| format!("failed to open {}", path.display()))?;
    let mut lines = BufReader::new(file).lines();
    let header = lines.next().transpose()?.context("CSV header is missing")?;
    ensure!(
        header == expected_header,
        "Path Risk V2 tape header mismatch"
    );
    lines
        .map(|line| {
            let fields = parse_line(&line?);
            ensure!(
                fields.len() == parse_line(expected_header).len(),
                "Path Risk V2 tape row width mismatch"
            );
            Ok(fields)
        })
        .collect()
}

fn parse_phase(value: &str) -> anyhow::Result<PathRiskV2Phase> {
    let runtime = match value {
        "m2" => PathRiskV2PhaseV1::M2,
        "m3" => PathRiskV2PhaseV1::M3,
        _ => anyhow::bail!("invalid Path Risk V2 phase {value}"),
    };
    Ok(match runtime {
        PathRiskV2PhaseV1::M2 => PathRiskV2Phase::M2,
        PathRiskV2PhaseV1::M3 => PathRiskV2Phase::M3,
    })
}
