use std::collections::{BTreeMap, BTreeSet};

use anyhow::ensure;
use serde::{Deserialize, Serialize};

use super::{
    FrozenM2ProbabilityModel, M2Candidate, M2DatasetRow, predict_m2_probability, validate_m2_model,
};

const MAX_SNAPSHOT_AGE_MS: i64 = 2_000;
const OBSERVATION_GRACE_MS: i64 = 5_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum M2LiveLifecycle {
    WaitingForWindow,
    WaitingForObservation,
    Predicted,
    PendingSettlement,
    Settled,
    NotEvaluable,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M2LiveAnchor {
    pub event_cluster_id: String,
    pub anchor_sample_time_ms: i64,
    pub window_start_ms: i64,
    pub target_settlement_ms: i64,
    pub strike_price: f64,
    pub m0_remaining_volatility_bps: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M2LiveSnapshot {
    pub observation_id: String,
    pub sample_time_ms: i64,
    pub price: f64,
    pub price_change_60s_bps: Option<f64>,
    pub high_confidence: bool,
    pub execution_grade: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M2LivePrediction {
    pub candidate: M2Candidate,
    pub model_version: String,
    pub scheduled_observation_ms: i64,
    pub predicted_at_ms: i64,
    pub snapshot_time_ms: i64,
    pub snapshot_age_ms: i64,
    pub observation_id: String,
    pub up_probability: f64,
    pub down_probability: f64,
    pub feature_values: Vec<f64>,
    pub actionable: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M2LiveCandidateState {
    pub candidate: M2Candidate,
    pub lifecycle: M2LiveLifecycle,
    pub scheduled_observation_ms: i64,
    pub prediction: Option<M2LivePrediction>,
    pub reason: Option<String>,
    pub actionable: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M2LiveEvent {
    pub event_cluster_id: String,
    pub anchor_sample_time_ms: i64,
    pub window_start_ms: i64,
    pub target_settlement_ms: i64,
    pub strike_price: f64,
    pub m0_remaining_volatility_bps: f64,
    pub candidates: BTreeMap<String, M2LiveCandidateState>,
    pub actionable: bool,
}

pub fn initialize_m2_live_event(
    anchor: M2LiveAnchor,
    models: &[FrozenM2ProbabilityModel],
) -> anyhow::Result<M2LiveEvent> {
    ensure!(
        anchor.target_settlement_ms == anchor.window_start_ms + 600_000,
        "M2 live event target does not match the ten-minute boundary"
    );
    ensure!(
        (anchor.window_start_ms..=anchor.window_start_ms + 10_000)
            .contains(&anchor.anchor_sample_time_ms),
        "M2 live event is missing a causal M0 anchor"
    );
    ensure!(
        anchor.strike_price.is_finite() && anchor.strike_price > 0.0,
        "M2 live event strike is invalid"
    );
    ensure!(
        anchor.m0_remaining_volatility_bps.is_finite() && anchor.m0_remaining_volatility_bps > 0.0,
        "M2 live event M0 volatility is invalid"
    );
    ensure!(
        models.len() == M2Candidate::ALL.len(),
        "M2 live event requires three frozen models"
    );
    let mut seen = BTreeSet::new();
    let mut candidates = BTreeMap::new();
    for model in models {
        validate_m2_model(model)?;
        ensure!(
            seen.insert(model.candidate),
            "M2 live event contains a duplicate candidate"
        );
        let scheduled_observation_ms =
            anchor.window_start_ms + model.candidate.phase().elapsed_ms();
        candidates.insert(
            model.candidate.name().to_string(),
            M2LiveCandidateState {
                candidate: model.candidate,
                lifecycle: M2LiveLifecycle::WaitingForObservation,
                scheduled_observation_ms,
                prediction: None,
                reason: None,
                actionable: false,
            },
        );
    }
    Ok(M2LiveEvent {
        event_cluster_id: anchor.event_cluster_id,
        anchor_sample_time_ms: anchor.anchor_sample_time_ms,
        window_start_ms: anchor.window_start_ms,
        target_settlement_ms: anchor.target_settlement_ms,
        strike_price: anchor.strike_price,
        m0_remaining_volatility_bps: anchor.m0_remaining_volatility_bps,
        candidates,
        actionable: false,
    })
}

pub fn update_m2_live_event(
    event: &mut M2LiveEvent,
    now_ms: i64,
    snapshots: &[M2LiveSnapshot],
    models: &[FrozenM2ProbabilityModel],
) -> anyhow::Result<()> {
    for model in models {
        let candidate_name = model.candidate.name();
        let state = event
            .candidates
            .get(candidate_name)
            .ok_or_else(|| anyhow::anyhow!("M2 live candidate `{candidate_name}` is missing"))?;
        if state.prediction.is_some() || state.lifecycle == M2LiveLifecycle::NotEvaluable {
            continue;
        }
        let scheduled_ms = state.scheduled_observation_ms;
        if now_ms < scheduled_ms {
            continue;
        }
        let snapshot = snapshots
            .iter()
            .filter(|snapshot| snapshot.sample_time_ms <= scheduled_ms)
            .max_by_key(|snapshot| snapshot.sample_time_ms);
        let Some(snapshot) = snapshot else {
            if now_ms > scheduled_ms + OBSERVATION_GRACE_MS {
                reject_candidate(
                    event
                        .candidates
                        .get_mut(candidate_name)
                        .expect("candidate checked above"),
                    "missing_causal_snapshot",
                );
            }
            continue;
        };
        let snapshot_age_ms = scheduled_ms - snapshot.sample_time_ms;
        if snapshot_age_ms > MAX_SNAPSHOT_AGE_MS {
            if now_ms > scheduled_ms + OBSERVATION_GRACE_MS {
                reject_candidate(
                    event
                        .candidates
                        .get_mut(candidate_name)
                        .expect("candidate checked above"),
                    "stale_snapshot",
                );
            }
            continue;
        }
        if !snapshot.high_confidence || !snapshot.execution_grade {
            if now_ms > scheduled_ms + OBSERVATION_GRACE_MS {
                reject_candidate(
                    event
                        .candidates
                        .get_mut(candidate_name)
                        .expect("candidate checked above"),
                    "snapshot_not_high_quality",
                );
            }
            continue;
        }
        if model.candidate == M2Candidate::M2ZMomentum && snapshot.price_change_60s_bps.is_none() {
            if now_ms > scheduled_ms + OBSERVATION_GRACE_MS {
                reject_candidate(
                    event
                        .candidates
                        .get_mut(candidate_name)
                        .expect("candidate checked above"),
                    "missing_momentum",
                );
            }
            continue;
        }
        let row = live_prediction_row(event, model.candidate, snapshot)?;
        let prediction = predict_m2_probability(model, &row)?;
        let feature_values = match model.candidate {
            M2Candidate::M2ZOnly => vec![row.z_remaining],
            M2Candidate::M2ZMomentum => vec![
                row.z_remaining,
                row.price_change_60s_bps
                    .expect("momentum checked before prediction"),
            ],
            M2Candidate::M3DistanceShadow => vec![row.distance_to_strike_bps],
        };
        let state = event
            .candidates
            .get_mut(candidate_name)
            .expect("candidate checked above");
        state.lifecycle = M2LiveLifecycle::Predicted;
        state.prediction = Some(M2LivePrediction {
            candidate: model.candidate,
            model_version: model.model_version.clone(),
            scheduled_observation_ms: scheduled_ms,
            predicted_at_ms: now_ms,
            snapshot_time_ms: snapshot.sample_time_ms,
            snapshot_age_ms,
            observation_id: snapshot.observation_id.clone(),
            up_probability: prediction.up_probability,
            down_probability: prediction.down_probability,
            feature_values,
            actionable: false,
        });
    }
    Ok(())
}

fn live_prediction_row(
    event: &M2LiveEvent,
    candidate: M2Candidate,
    snapshot: &M2LiveSnapshot,
) -> anyhow::Result<M2DatasetRow> {
    let phase = candidate.phase();
    let distance_to_strike_bps = (snapshot.price / event.strike_price - 1.0) * 10_000.0;
    let remaining_fraction = phase.remaining_secs() as f64 / 600.0;
    let denominator = event.m0_remaining_volatility_bps * remaining_fraction.sqrt();
    let z_remaining = distance_to_strike_bps / denominator;
    ensure!(
        distance_to_strike_bps.is_finite() && z_remaining.is_finite(),
        "M2 live derived feature is not finite"
    );
    Ok(M2DatasetRow {
        event_cluster_id: event.event_cluster_id.clone(),
        phase,
        window_start_ms: event.window_start_ms,
        observation_time_ms: snapshot.sample_time_ms,
        observation_id: snapshot.observation_id.clone(),
        target_settlement_ms: event.target_settlement_ms,
        strike_price: event.strike_price,
        current_price: snapshot.price,
        distance_to_strike_bps,
        m0_remaining_volatility_bps: event.m0_remaining_volatility_bps,
        remaining_secs: phase.remaining_secs(),
        z_remaining,
        price_change_60s_bps: snapshot.price_change_60s_bps,
        actual_up: false,
    })
}

fn reject_candidate(state: &mut M2LiveCandidateState, reason: &str) {
    state.lifecycle = M2LiveLifecycle::NotEvaluable;
    state.reason = Some(reason.to_string());
}
