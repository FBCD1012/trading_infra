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
    let complete_events = complete_event_ids(rows);
    let mut event_times = rows
        .iter()
        .filter(|row| complete_events.contains(&row.event_cluster_id))
        .fold(BTreeMap::<String, i64>::new(), |mut events, row| {
            events
                .entry(row.event_cluster_id.clone())
                .and_modify(|time| *time = (*time).min(row.sample_time_ms))
                .or_insert(row.sample_time_ms);
            events
        })
        .into_iter()
        .collect::<Vec<_>>();
    event_times.sort_by_key(|(_, time)| *time);
    ensure!(
        event_times.len() >= 4,
        "at least four complete events are required to train the cross-market suite"
    );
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
    crate::storage::atomic_json::write_pretty_durable(markov_path, &suite.markov)
        .with_context(|| format!("failed to persist {}", markov_path.display()))?;
    crate::storage::atomic_json::write_pretty_durable(fusion_path, &suite.fusion)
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
