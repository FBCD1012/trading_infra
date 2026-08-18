use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

use anyhow::{Context, ensure};

use crate::{
    alpha::{
        FrozenCrossMarketFusionModelV1, FrozenPolyMarkovModelV1, PolyMarkovObservation,
        project_poly_path,
    },
    features::poly_two_leg_time::SamplePhase,
    research::{
        cross_market_fusion::{CrossMarketFusionTrainingEvent, train_cross_market_fusion_model},
        poly_markov::{PolyMarkovTrainingEvent, train_poly_markov_model},
        poly_two_leg_report::PolyTwoLegReportRow,
    },
};

pub const POLY_TIME_PROTOCOL_VERSION: &str = "poly-two-leg-time-v1";
pub const FUSION_PROTOCOL_VERSION: &str = "cross-market-fusion-v1";

#[derive(Debug, Clone)]
pub struct TrainedCrossMarketModelSuite {
    pub markov: FrozenPolyMarkovModelV1,
    pub fusion: FrozenCrossMarketFusionModelV1,
    pub markov_training_events: usize,
    pub fusion_training_events: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CrossMarketModelSuiteReadiness {
    pub raw_complete_events: usize,
    pub fusion_complete_events: usize,
    pub blockers: Vec<String>,
}

pub fn cross_market_model_suite_readiness(
    rows: &[PolyTwoLegReportRow],
    markov_train_fraction: f64,
) -> anyhow::Result<CrossMarketModelSuiteReadiness> {
    ensure!(
        markov_train_fraction.is_finite()
            && markov_train_fraction > 0.0
            && markov_train_fraction < 1.0,
        "Markov training fraction must be inside (0, 1)"
    );
    let event_times = raw_complete_event_times(rows);
    let raw_complete_events = event_times.len();
    let mut blockers = Vec::new();
    if raw_complete_events < 4 {
        blockers.push("raw_markov_training_events<4".to_string());
        return Ok(CrossMarketModelSuiteReadiness {
            raw_complete_events,
            fusion_complete_events: 0,
            blockers,
        });
    }
    let split = ((raw_complete_events as f64 * markov_train_fraction).floor() as usize)
        .clamp(1, raw_complete_events - 1);
    let markov_event_ids = event_times[..split]
        .iter()
        .map(|(event_id, _)| event_id.as_str())
        .collect::<BTreeSet<_>>();
    let markov_trained_through_ms = rows
        .iter()
        .filter(|row| markov_event_ids.contains(row.event_cluster_id.as_str()))
        .map(|row| row.target_markout_ms)
        .max()
        .unwrap_or_default();
    let fusion_event_ids = event_times[split..]
        .iter()
        .filter(|(_, sample_time_ms)| *sample_time_ms > markov_trained_through_ms)
        .map(|(event_id, _)| event_id.as_str())
        .collect::<BTreeSet<_>>();
    if fusion_event_ids.is_empty() {
        blockers.push("strictly_future_fusion_training_events_missing".to_string());
    }
    let fusion_complete_events = fusion_event_ids
        .iter()
        .filter(|event_id| event_has_complete_binance_fair_rows(rows, event_id))
        .count();
    if fusion_complete_events != fusion_event_ids.len() {
        blockers.push("binance_fair_training_events_missing".to_string());
    }
    let binance_versions = rows
        .iter()
        .filter(|row| fusion_event_ids.contains(row.event_cluster_id.as_str()))
        .filter(|row| row.binance_ready)
        .map(|row| row.binance_model_version.as_str())
        .filter(|version| !version.is_empty())
        .collect::<BTreeSet<_>>();
    if binance_versions.len() != 1 {
        blockers.push("binance_fair_model_version_unavailable".to_string());
    }
    Ok(CrossMarketModelSuiteReadiness {
        raw_complete_events,
        fusion_complete_events,
        blockers,
    })
}

pub fn train_cross_market_model_suite(
    rows: &[PolyTwoLegReportRow],
    markov_train_fraction: f64,
) -> anyhow::Result<TrainedCrossMarketModelSuite> {
    ensure!(
        markov_train_fraction.is_finite()
            && markov_train_fraction > 0.0
            && markov_train_fraction < 1.0,
        "Markov training fraction must be inside (0, 1)"
    );
    let readiness = cross_market_model_suite_readiness(rows, markov_train_fraction)?;
    ensure!(
        readiness.raw_complete_events >= 4,
        "Markov calibration rows are missing complete raw phase, probability, volatility, or z_to_strike"
    );
    ensure!(
        readiness.blockers.is_empty(),
        "cross-market model suite is not ready: {}",
        readiness.blockers.join(";")
    );
    let event_times = raw_complete_event_times(rows);
    let complete_events = event_times
        .iter()
        .map(|(event_id, _)| event_id.clone())
        .collect::<BTreeSet<_>>();
    let split = ((event_times.len() as f64 * markov_train_fraction).floor() as usize)
        .clamp(1, event_times.len() - 1);
    let markov_event_ids = event_times[..split]
        .iter()
        .map(|(event_id, _)| event_id.as_str())
        .collect::<BTreeSet<_>>();
    let intermediate_z = rows
        .iter()
        .filter(|row| {
            complete_events.contains(&row.event_cluster_id)
                && parse_phase(&row.sample_phase) == Some(SamplePhase::M5)
        })
        .filter_map(|row| row.z_to_strike.map(|z| (row.event_cluster_id.as_str(), z)))
        .collect::<BTreeMap<_, _>>();
    let markov_rows = rows
        .iter()
        .filter(|row| markov_event_ids.contains(row.event_cluster_id.as_str()))
        .filter_map(|row| markov_training_event(row, &intermediate_z))
        .collect::<Vec<_>>();
    ensure!(
        complete_markov_training_events(&markov_rows) == markov_event_ids.len(),
        "Markov calibration rows are missing complete raw phase, probability, volatility, or z_to_strike"
    );
    let markov = train_poly_markov_model(
        &markov_rows,
        POLY_TIME_PROTOCOL_VERSION,
        [-1.0, -0.25, 0.25, 1.0],
        vec![0.20, 0.40, 0.60, 0.80],
        vec![10.0, 20.0, 35.0, 60.0],
        5.0,
    )?;
    let fusion_event_ids = event_times[split..]
        .iter()
        .filter(|(_, sample_time_ms)| *sample_time_ms > markov.trained_through_ms)
        .map(|(event_id, _)| event_id.as_str())
        .collect::<BTreeSet<_>>();
    ensure!(
        !fusion_event_ids.is_empty(),
        "no strictly future events remain for fusion training"
    );

    let fusion_rows = rows
        .iter()
        .filter(|row| fusion_event_ids.contains(row.event_cluster_id.as_str()))
        .filter_map(|row| fusion_training_event(row, &markov))
        .collect::<Vec<_>>();
    let fusion_training_events = complete_fusion_training_events(&fusion_rows);
    ensure!(
        fusion_training_events == fusion_event_ids.len(),
        "fusion calibration rows are missing prior Markov projection or Binance fair probability"
    );
    let fusion = train_cross_market_fusion_model(
        &fusion_rows,
        FUSION_PROTOCOL_VERSION,
        vec![0.20, 0.40, 0.60, 0.80],
        5.0,
    )?;
    Ok(TrainedCrossMarketModelSuite {
        markov,
        fusion,
        markov_training_events: markov_event_ids.len(),
        fusion_training_events,
    })
}

fn complete_markov_training_events(rows: &[PolyMarkovTrainingEvent]) -> usize {
    let expected = BTreeSet::from([
        SamplePhase::M0,
        SamplePhase::M3,
        SamplePhase::M5,
        SamplePhase::M8,
    ]);
    rows.iter()
        .fold(
            BTreeMap::<&str, BTreeSet<SamplePhase>>::new(),
            |mut events, row| {
                events
                    .entry(row.event_id.as_str())
                    .or_default()
                    .insert(row.phase);
                events
            },
        )
        .into_values()
        .filter(|phases| phases == &expected)
        .count()
}

fn complete_fusion_training_events(rows: &[CrossMarketFusionTrainingEvent]) -> usize {
    let expected = BTreeSet::from([
        SamplePhase::M0,
        SamplePhase::M3,
        SamplePhase::M5,
        SamplePhase::M8,
    ]);
    rows.iter()
        .fold(
            BTreeMap::<&str, BTreeSet<SamplePhase>>::new(),
            |mut events, row| {
                events
                    .entry(row.event_id.as_str())
                    .or_default()
                    .insert(row.phase);
                events
            },
        )
        .into_values()
        .filter(|phases| phases == &expected)
        .count()
}

pub fn persist_cross_market_model_suite(
    suite: &TrainedCrossMarketModelSuite,
    markov_path: &Path,
    fusion_path: &Path,
) -> anyhow::Result<(PathBuf, PathBuf)> {
    suite.markov.validate()?;
    suite.fusion.validate()?;
    trading_infra::storage::atomic_json::write_pretty_durable(markov_path, &suite.markov)
        .with_context(|| format!("failed to persist {}", markov_path.display()))?;
    trading_infra::storage::atomic_json::write_pretty_durable(fusion_path, &suite.fusion)
        .with_context(|| format!("failed to persist {}", fusion_path.display()))?;
    Ok((markov_path.to_path_buf(), fusion_path.to_path_buf()))
}

pub fn replay_prior_poly_projections(
    rows: &mut [PolyTwoLegReportRow],
    markov: &FrozenPolyMarkovModelV1,
) {
    for row in rows {
        if row.poly_path_ready || row.sample_time_ms <= markov.trained_through_ms {
            continue;
        }
        let Some(phase) = parse_phase(&row.sample_phase) else {
            continue;
        };
        let Some(z_to_strike) = row.z_to_strike else {
            continue;
        };
        let Some(remaining_volatility_bps) = row.remaining_volatility_bps else {
            continue;
        };
        let Some(leg_up_probability) = row.active_leg_up_probability else {
            continue;
        };
        let projection = project_poly_path(
            markov,
            &PolyMarkovObservation {
                observation_id: row.sample_id.clone(),
                sample_time_ms: row.sample_time_ms,
                phase,
                z_to_strike,
                remaining_volatility_bps,
                leg_up_probability,
            },
            POLY_TIME_PROTOCOL_VERSION,
        );
        if projection.ready {
            row.poly_path_up_probability = projection.up_probability;
            row.poly_path_ready = true;
            row.poly_backoff_level = format!("offline_replay:{}", projection.backoff_level);
            row.markov_model_version = markov.model_version.clone();
        }
    }
}

fn complete_event_ids(rows: &[PolyTwoLegReportRow]) -> BTreeSet<String> {
    let mut phases = BTreeMap::<&str, BTreeSet<SamplePhase>>::new();
    for row in rows
        .iter()
        .filter(|row| row.timely && matches!(row.outcome.as_str(), "WIN" | "LOSS"))
    {
        if let Some(phase) = parse_phase(&row.sample_phase) {
            phases
                .entry(row.event_cluster_id.as_str())
                .or_default()
                .insert(phase);
        }
    }
    let expected = BTreeSet::from([
        SamplePhase::M0,
        SamplePhase::M3,
        SamplePhase::M5,
        SamplePhase::M8,
    ]);
    phases
        .into_iter()
        .filter(|(_, phases)| phases == &expected)
        .map(|(event_id, _)| event_id.to_string())
        .collect()
}

fn raw_complete_event_times(rows: &[PolyTwoLegReportRow]) -> Vec<(String, i64)> {
    let complete_events = complete_event_ids(rows);
    let intermediate_z = rows
        .iter()
        .filter(|row| {
            complete_events.contains(&row.event_cluster_id)
                && parse_phase(&row.sample_phase) == Some(SamplePhase::M5)
        })
        .filter_map(|row| row.z_to_strike.map(|z| (row.event_cluster_id.as_str(), z)))
        .collect::<BTreeMap<_, _>>();
    let expected = BTreeSet::from([
        SamplePhase::M0,
        SamplePhase::M3,
        SamplePhase::M5,
        SamplePhase::M8,
    ]);
    let mut event_times = complete_events
        .into_iter()
        .filter_map(|event_id| {
            let complete_phases = rows
                .iter()
                .filter(|row| row.event_cluster_id == event_id)
                .filter_map(|row| {
                    markov_training_event(row, &intermediate_z).map(|event| event.phase)
                })
                .collect::<BTreeSet<_>>();
            (complete_phases == expected).then(|| {
                let sample_time_ms = rows
                    .iter()
                    .filter(|row| row.event_cluster_id == event_id)
                    .map(|row| row.sample_time_ms)
                    .min()
                    .unwrap_or_default();
                (event_id, sample_time_ms)
            })
        })
        .collect::<Vec<_>>();
    event_times.sort_by_key(|(_, time)| *time);
    event_times
}

fn event_has_complete_binance_fair_rows(rows: &[PolyTwoLegReportRow], event_id: &str) -> bool {
    let phases = rows
        .iter()
        .filter(|row| {
            row.event_cluster_id == event_id
                && row.binance_ready
                && row.binance_fair_up_probability.is_some()
                && !row.binance_model_version.is_empty()
        })
        .filter_map(|row| parse_phase(&row.sample_phase))
        .collect::<BTreeSet<_>>();
    phases
        == BTreeSet::from([
            SamplePhase::M0,
            SamplePhase::M3,
            SamplePhase::M5,
            SamplePhase::M8,
        ])
}

fn markov_training_event(
    row: &PolyTwoLegReportRow,
    intermediate_z: &BTreeMap<&str, f64>,
) -> Option<PolyMarkovTrainingEvent> {
    let phase = parse_phase(&row.sample_phase)?;
    let to_z_to_strike = match phase {
        SamplePhase::M0 | SamplePhase::M3 => *intermediate_z.get(row.event_cluster_id.as_str())?,
        SamplePhase::M5 | SamplePhase::M8 => {
            if row.up_win {
                2.0
            } else {
                -2.0
            }
        }
    };
    Some(PolyMarkovTrainingEvent {
        event_id: row.event_cluster_id.clone(),
        phase,
        sample_time_ms: row.sample_time_ms,
        target_markout_ms: row.target_markout_ms,
        timely: row.timely,
        complete: true,
        from_z_to_strike: row.z_to_strike?,
        to_z_to_strike,
        remaining_volatility_bps: row.remaining_volatility_bps?,
        leg_up_probability: row.active_leg_up_probability?,
    })
}

fn fusion_training_event(
    row: &PolyTwoLegReportRow,
    markov: &FrozenPolyMarkovModelV1,
) -> Option<CrossMarketFusionTrainingEvent> {
    let phase = parse_phase(&row.sample_phase)?;
    let projection = project_poly_path(
        markov,
        &PolyMarkovObservation {
            observation_id: row.sample_id.clone(),
            sample_time_ms: row.sample_time_ms,
            phase,
            z_to_strike: row.z_to_strike?,
            remaining_volatility_bps: row.remaining_volatility_bps?,
            leg_up_probability: row.active_leg_up_probability?,
        },
        POLY_TIME_PROTOCOL_VERSION,
    );
    Some(CrossMarketFusionTrainingEvent {
        event_id: row.event_cluster_id.clone(),
        observation_id: row.sample_id.clone(),
        phase,
        sample_time_ms: row.sample_time_ms,
        target_markout_ms: row.target_markout_ms,
        timely: row.timely,
        complete: true,
        poly_up_probability: projection
            .ready
            .then_some(projection.up_probability)
            .flatten()?,
        binance_up_probability: row
            .binance_ready
            .then_some(row.binance_fair_up_probability)
            .flatten()?,
        up_win: row.up_win,
    })
}

fn parse_phase(value: &str) -> Option<SamplePhase> {
    match value {
        "M0" | "m0" => Some(SamplePhase::M0),
        "M3" | "m3" => Some(SamplePhase::M3),
        "M5" | "m5" => Some(SamplePhase::M5),
        "M8" | "m8" => Some(SamplePhase::M8),
        _ => None,
    }
}
