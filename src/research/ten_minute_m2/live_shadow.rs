use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, OpenOptions},
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
};

use anyhow::{Context, ensure};
use chrono::Utc;
use serde::{Deserialize, Serialize};

use super::dataset::{
    EXPECTED_MARKOUT_SCHEMA, EXPECTED_MICROSTRUCTURE_SCHEMA, csv_field, csv_indexes, parse_bool,
    parse_timestamp_ms, split_csv_line,
};
use super::{
    FrozenM2ProbabilityModel, M2Candidate, M2DatasetRow, load_m2_future_state, load_m2_model,
    predict_m2_probability, validate_m2_model,
};

const MAX_SNAPSHOT_AGE_MS: i64 = 2_000;
const OBSERVATION_GRACE_MS: i64 = 5_000;
const MAX_MARKOUT_LAG_MS: i64 = 5_000;
const TEN_MINUTE_SAMPLE_SCHEMA: &str = "ten_minute_pricing_sample.v4";
pub const M2_LIVE_SCHEMA_VERSION: &str = "ten-minute-m2-live-shadow.v1";
pub const M2_LIVE_STATE_FILE: &str = "m2_live_shadow_state_v1.json";
pub const M2_LIVE_EVENTS_FILE: &str = "m2_live_shadow_events_v1.csv";
const M2_LIVE_LOCK_FILE: &str = "m2_live_shadow_state_v1.lock";
const LIVE_EVENT_HEADER: &str = "candidate,model_version,event_cluster_id,window_start_ms,scheduled_observation_ms,predicted_at_ms,target_settlement_ms,settlement_time_ms,up_probability,outcome,result,brier,reason,actionable";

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
    pub result: Option<M2LiveResult>,
    pub brier: Option<f64>,
    pub actionable: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum M2LiveOutcome {
    Up,
    Down,
    Flat,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum M2LiveResult {
    Hit,
    Miss,
    Neutral,
    NotEvaluable,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M2LiveSettlement {
    pub target_settlement_ms: i64,
    pub settlement_time_ms: i64,
    pub settlement_price_source: String,
    pub lag_ms: i64,
    pub strike_price: f64,
    pub settlement_price: f64,
    pub price_change_usdt: f64,
    pub price_change_bps: f64,
    pub outcome: M2LiveOutcome,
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
    pub settlement: Option<M2LiveSettlement>,
    pub actionable: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M2LiveState {
    pub schema_version: String,
    pub identity_sha256: String,
    pub updated_at_ms: i64,
    pub events: Vec<M2LiveEvent>,
    pub actionable: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct M2LiveUpdateResult {
    pub state: M2LiveState,
    pub appended_rows: usize,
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
                result: None,
                brier: None,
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
        settlement: None,
        actionable: false,
    })
}

pub fn load_m2_live_state(output_dir: &Path) -> anyhow::Result<M2LiveState> {
    let path = output_dir.join(M2_LIVE_STATE_FILE);
    let bytes = fs::read(&path).with_context(|| format!("failed to read {}", path.display()))?;
    let state: M2LiveState = serde_json::from_slice(&bytes)
        .with_context(|| format!("invalid M2 live shadow state {}", path.display()))?;
    ensure!(
        state.schema_version == M2_LIVE_SCHEMA_VERSION && !state.actionable,
        "unsupported or actionable M2 live shadow state"
    );
    ensure!(
        state.events.iter().all(|event| !event.actionable
            && event
                .candidates
                .values()
                .all(|candidate| !candidate.actionable
                    && candidate
                        .prediction
                        .as_ref()
                        .is_none_or(|prediction| !prediction.actionable))),
        "M2 live shadow state contains actionable output"
    );
    Ok(state)
}

pub fn update_m2_live_shadow(
    output_dir: &Path,
    samples_path: &Path,
) -> anyhow::Result<M2LiveUpdateResult> {
    update_m2_live_shadow_at(output_dir, samples_path, Utc::now().timestamp_millis())
}

pub fn update_m2_live_shadow_at(
    output_dir: &Path,
    samples_path: &Path,
    now_ms: i64,
) -> anyhow::Result<M2LiveUpdateResult> {
    ensure!(now_ms > 0, "M2 live shadow update time is invalid");
    let _lock = M2LiveUpdateLock::acquire(&output_dir.join(M2_LIVE_LOCK_FILE))?;
    let future_state = load_m2_future_state(output_dir)?;
    let models = load_live_models(output_dir, &future_state.identity)?;
    let state_path = output_dir.join(M2_LIVE_STATE_FILE);
    let mut state = if state_path.exists() {
        let state = load_m2_live_state(output_dir)?;
        ensure!(
            state.identity_sha256 == future_state.identity.identity_sha256,
            "M2 live/future identity mismatch"
        );
        state
    } else {
        M2LiveState {
            schema_version: M2_LIVE_SCHEMA_VERSION.to_string(),
            identity_sha256: future_state.identity.identity_sha256.clone(),
            updated_at_ms: now_ms,
            events: Vec::new(),
            actionable: false,
        }
    };

    if let Some(anchor) = load_latest_m2_live_anchor(samples_path, now_ms)?
        && !state
            .events
            .iter()
            .any(|event| event.event_cluster_id == anchor.event_cluster_id)
    {
        state
            .events
            .push(initialize_m2_live_event(anchor, &models)?);
    }
    for event in &mut state.events {
        let needs_snapshot = event.candidates.values().any(|candidate| {
            candidate.prediction.is_none()
                && candidate.lifecycle != M2LiveLifecycle::NotEvaluable
                && now_ms >= candidate.scheduled_observation_ms
        });
        if needs_snapshot {
            let snapshots = load_m2_live_snapshots(
                &future_state.identity.microstructure_path,
                event.window_start_ms,
                event.target_settlement_ms,
            )?;
            update_m2_live_event(event, now_ms, &snapshots, &models)?;
        }
        if now_ms >= event.target_settlement_ms && event.settlement.is_none() {
            reconcile_m2_live_settlement(&future_state.identity.markout_path, event)?;
        }
    }
    state
        .events
        .sort_by(|left, right| left.window_start_ms.cmp(&right.window_start_ms));
    if state.events.len() > 12 {
        state.events.drain(0..state.events.len() - 12);
    }
    state.updated_at_ms = now_ms;
    let appended_rows = append_terminal_events(output_dir, &state.events)?;
    crate::storage::atomic_json::write_pretty_durable(&state_path, &state)?;
    let state = load_m2_live_state(output_dir)?;
    Ok(M2LiveUpdateResult {
        state,
        appended_rows,
    })
}

pub fn load_latest_m2_live_anchor(
    samples_path: &Path,
    now_ms: i64,
) -> anyhow::Result<Option<M2LiveAnchor>> {
    let file = fs::File::open(samples_path)
        .with_context(|| format!("failed to open M2 live samples {}", samples_path.display()))?;
    let mut lines = BufReader::new(file).lines();
    let header = lines
        .next()
        .transpose()?
        .context("M2 live samples CSV is empty")?;
    let indexes = csv_indexes(&header);
    for required in [
        "schema_version",
        "event_cluster_id",
        "sample_time",
        "window_start_time",
        "target_settlement_time",
        "strike_price",
        "remaining_volatility_bps",
    ] {
        ensure!(
            indexes.contains_key(required),
            "M2 live samples CSV missing `{required}`"
        );
    }
    let mut by_event = BTreeMap::<String, M2LiveAnchor>::new();
    for line in lines {
        let fields = split_csv_line(&line?);
        if fields.iter().all(|field| field.trim().is_empty()) {
            continue;
        }
        let field = |name: &str| csv_field(&fields, &indexes, name);
        if field("schema_version") != Some(TEN_MINUTE_SAMPLE_SCHEMA) {
            continue;
        }
        let Some(event_cluster_id) = field("event_cluster_id").filter(|value| !value.is_empty())
        else {
            continue;
        };
        let Some(anchor_sample_time_ms) = field("sample_time").and_then(parse_timestamp_ms) else {
            continue;
        };
        let Some(window_start_ms) = field("window_start_time").and_then(parse_timestamp_ms) else {
            continue;
        };
        let Some(target_settlement_ms) =
            field("target_settlement_time").and_then(parse_timestamp_ms)
        else {
            continue;
        };
        let Some(strike_price) = finite_positive(field("strike_price")) else {
            continue;
        };
        let Some(m0_remaining_volatility_bps) = finite_positive(field("remaining_volatility_bps"))
        else {
            continue;
        };
        if target_settlement_ms != window_start_ms + 600_000
            || !(window_start_ms..=window_start_ms + 10_000).contains(&anchor_sample_time_ms)
            || window_start_ms > now_ms
            || now_ms > target_settlement_ms + MAX_MARKOUT_LAG_MS
        {
            continue;
        }
        let anchor = M2LiveAnchor {
            event_cluster_id: event_cluster_id.to_string(),
            anchor_sample_time_ms,
            window_start_ms,
            target_settlement_ms,
            strike_price,
            m0_remaining_volatility_bps,
        };
        match by_event.entry(event_cluster_id.to_string()) {
            std::collections::btree_map::Entry::Vacant(entry) => {
                entry.insert(anchor);
            }
            std::collections::btree_map::Entry::Occupied(mut entry) => {
                if anchor.anchor_sample_time_ms < entry.get().anchor_sample_time_ms {
                    entry.insert(anchor);
                }
            }
        }
    }
    Ok(by_event
        .into_values()
        .max_by_key(|anchor| anchor.window_start_ms))
}

pub fn load_m2_live_snapshots(
    microstructure_path: &Path,
    window_start_ms: i64,
    target_settlement_ms: i64,
) -> anyhow::Result<Vec<M2LiveSnapshot>> {
    let file = fs::File::open(microstructure_path).with_context(|| {
        format!(
            "failed to open M2 live microstructure {}",
            microstructure_path.display()
        )
    })?;
    let mut lines = BufReader::new(file).lines();
    let header = lines
        .next()
        .transpose()?
        .context("M2 live microstructure CSV is empty")?;
    let indexes = csv_indexes(&header);
    for required in [
        "schema_version",
        "observation_id",
        "sample_time",
        "price",
        "price_change_60s_bps",
        "data_confidence",
        "execution_grade",
    ] {
        ensure!(
            indexes.contains_key(required),
            "M2 live microstructure CSV missing `{required}`"
        );
    }
    let mut snapshots = Vec::new();
    for line in lines {
        let fields = split_csv_line(&line?);
        if fields.iter().all(|field| field.trim().is_empty()) {
            continue;
        }
        let field = |name: &str| csv_field(&fields, &indexes, name);
        if field("schema_version") != Some(EXPECTED_MICROSTRUCTURE_SCHEMA) {
            continue;
        }
        let Some(observation_id) = field("observation_id").filter(|value| !value.is_empty()) else {
            continue;
        };
        let Some(sample_time_ms) = field("sample_time").and_then(parse_timestamp_ms) else {
            continue;
        };
        if !(window_start_ms..=target_settlement_ms).contains(&sample_time_ms) {
            continue;
        }
        let Some(price) = finite_positive(field("price")) else {
            continue;
        };
        let price_change_60s_bps = field("price_change_60s_bps")
            .filter(|value| !value.trim().is_empty())
            .and_then(|value| value.parse::<f64>().ok())
            .filter(|value| value.is_finite());
        snapshots.push(M2LiveSnapshot {
            observation_id: observation_id.to_string(),
            sample_time_ms,
            price,
            price_change_60s_bps,
            high_confidence: field("data_confidence") == Some("High"),
            execution_grade: field("execution_grade").and_then(parse_bool) == Some(true),
        });
    }
    snapshots.sort_by(|left, right| {
        left.sample_time_ms
            .cmp(&right.sample_time_ms)
            .then_with(|| left.observation_id.cmp(&right.observation_id))
    });
    Ok(snapshots)
}

pub fn reconcile_m2_live_settlement(
    markouts_path: &Path,
    event: &mut M2LiveEvent,
) -> anyhow::Result<()> {
    if event.settlement.is_some() {
        return Ok(());
    }
    let file = fs::File::open(markouts_path).with_context(|| {
        format!(
            "failed to open M2 live markouts {}",
            markouts_path.display()
        )
    })?;
    let mut lines = BufReader::new(file).lines();
    let header = lines
        .next()
        .transpose()?
        .context("M2 live markouts CSV is empty")?;
    let indexes = csv_indexes(&header);
    for required in [
        "schema_version",
        "event_cluster_id",
        "target_markout_time",
        "actual_markout_time",
        "settlement_price_source",
        "lag_ms",
        "timely",
        "settlement_price",
        "outcome",
    ] {
        ensure!(
            indexes.contains_key(required),
            "M2 live markouts CSV missing `{required}`"
        );
    }
    for line in lines {
        let fields = split_csv_line(&line?);
        if fields.iter().all(|field| field.trim().is_empty()) {
            continue;
        }
        let field = |name: &str| csv_field(&fields, &indexes, name);
        if field("schema_version") != Some(EXPECTED_MARKOUT_SCHEMA)
            || field("event_cluster_id") != Some(event.event_cluster_id.as_str())
            || field("target_markout_time").and_then(parse_timestamp_ms)
                != Some(event.target_settlement_ms)
        {
            continue;
        }
        if field("settlement_price_source") != Some("AggTradeLast") {
            reject_event(event, "ambiguous_settlement");
            return Ok(());
        }
        let lag_ms = field("lag_ms").and_then(|value| value.parse::<i64>().ok());
        let timely = field("timely").and_then(parse_bool) == Some(true);
        if !timely || !lag_ms.is_some_and(|lag| (0..=MAX_MARKOUT_LAG_MS).contains(&lag)) {
            reject_event(event, "late_settlement");
            return Ok(());
        }
        let outcome = match field("outcome") {
            Some("WIN") => M2LiveOutcome::Up,
            Some("LOSS") => M2LiveOutcome::Down,
            Some("FLAT") => {
                reject_event(event, "flat_settlement");
                return Ok(());
            }
            _ => {
                reject_event(event, "ambiguous_settlement");
                return Ok(());
            }
        };
        let Some(settlement_time_ms) = field("actual_markout_time").and_then(parse_timestamp_ms)
        else {
            reject_event(event, "incomplete_settlement");
            return Ok(());
        };
        let Some(settlement_price) = finite_positive(field("settlement_price")) else {
            reject_event(event, "incomplete_settlement");
            return Ok(());
        };
        let actual_up = outcome == M2LiveOutcome::Up;
        for candidate in event.candidates.values_mut() {
            let Some(prediction) = candidate.prediction.as_ref() else {
                if candidate.reason.is_none() {
                    reject_candidate(candidate, "missing_prediction");
                }
                continue;
            };
            candidate.lifecycle = M2LiveLifecycle::Settled;
            candidate.result = Some(if (prediction.up_probability - 0.5).abs() < f64::EPSILON {
                M2LiveResult::Neutral
            } else if (prediction.up_probability > 0.5) == actual_up {
                M2LiveResult::Hit
            } else {
                M2LiveResult::Miss
            });
            candidate.brier = Some((prediction.up_probability - f64::from(actual_up)).powi(2));
        }
        let price_change_usdt = settlement_price - event.strike_price;
        event.settlement = Some(M2LiveSettlement {
            target_settlement_ms: event.target_settlement_ms,
            settlement_time_ms,
            settlement_price_source: "AggTradeLast".to_string(),
            lag_ms: lag_ms.expect("valid lag checked above"),
            strike_price: event.strike_price,
            settlement_price,
            price_change_usdt,
            price_change_bps: price_change_usdt / event.strike_price * 10_000.0,
            outcome,
        });
        return Ok(());
    }
    Ok(())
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
        let latest_causal_snapshot = snapshots
            .iter()
            .filter(|snapshot| snapshot.sample_time_ms <= scheduled_ms)
            .max_by_key(|snapshot| snapshot.sample_time_ms);
        let Some(latest_causal_snapshot) = latest_causal_snapshot else {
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
        let latest_snapshot_age_ms = scheduled_ms - latest_causal_snapshot.sample_time_ms;
        if latest_snapshot_age_ms > MAX_SNAPSHOT_AGE_MS {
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
        let snapshot = snapshots
            .iter()
            .filter(|snapshot| {
                snapshot.sample_time_ms <= scheduled_ms
                    && scheduled_ms - snapshot.sample_time_ms <= MAX_SNAPSHOT_AGE_MS
                    && snapshot.high_confidence
                    && snapshot.execution_grade
            })
            .max_by_key(|snapshot| snapshot.sample_time_ms);
        let Some(snapshot) = snapshot else {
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
        };
        let snapshot_age_ms = scheduled_ms - snapshot.sample_time_ms;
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

fn reject_event(event: &mut M2LiveEvent, reason: &str) {
    for candidate in event.candidates.values_mut() {
        reject_candidate(candidate, reason);
        candidate.result = None;
        candidate.brier = None;
    }
}

fn finite_positive(value: Option<&str>) -> Option<f64> {
    value
        .and_then(|value| value.parse::<f64>().ok())
        .filter(|value| value.is_finite() && *value > 0.0)
}

fn load_live_models(
    output_dir: &Path,
    identity: &super::M2FutureIdentity,
) -> anyhow::Result<Vec<FrozenM2ProbabilityModel>> {
    M2Candidate::ALL
        .into_iter()
        .map(|candidate| {
            let model = load_m2_model(
                &output_dir
                    .join("models")
                    .join(format!("{}.json", candidate.name())),
            )?;
            let expected = identity
                .models
                .iter()
                .find(|expected| expected.candidate == candidate)
                .context("M2 live identity is missing a candidate")?;
            ensure!(
                model.model_version == expected.model_version
                    && model.protocol_hash == expected.protocol_hash,
                "M2 live model identity mismatch"
            );
            Ok(model)
        })
        .collect()
}

fn append_terminal_events(output_dir: &Path, events: &[M2LiveEvent]) -> anyhow::Result<usize> {
    let path = output_dir.join(M2_LIVE_EVENTS_FILE);
    if !path.exists() {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .with_context(|| format!("failed to create {}", path.display()))?;
        writeln!(file, "{LIVE_EVENT_HEADER}")?;
        file.sync_all()?;
    }
    let existing = load_terminal_keys(&path)?;
    let mut rows = Vec::new();
    for event in events {
        let terminal = event.settlement.is_some()
            || event.candidates.values().all(|candidate| {
                matches!(
                    candidate.lifecycle,
                    M2LiveLifecycle::Settled | M2LiveLifecycle::NotEvaluable
                )
            });
        if !terminal {
            continue;
        }
        for candidate in event.candidates.values() {
            let key = format!("{}:{}", candidate.candidate.name(), event.event_cluster_id);
            if existing.contains(&key) {
                continue;
            }
            let prediction = candidate.prediction.as_ref();
            let settlement = event.settlement.as_ref();
            rows.push(format!(
                "{},{},{},{},{},{},{},{},{},{},{},{},{},false",
                candidate.candidate.name(),
                prediction.map_or("", |value| value.model_version.as_str()),
                event.event_cluster_id,
                event.window_start_ms,
                candidate.scheduled_observation_ms,
                prediction.map_or_else(String::new, |value| value.predicted_at_ms.to_string()),
                event.target_settlement_ms,
                settlement.map_or_else(String::new, |value| value.settlement_time_ms.to_string()),
                prediction
                    .map_or_else(String::new, |value| format!("{:.12}", value.up_probability)),
                settlement.map_or_else(String::new, |value| {
                    format!("{:?}", value.outcome).to_ascii_uppercase()
                }),
                candidate.result.map_or_else(String::new, |value| {
                    format!("{:?}", value).to_ascii_uppercase()
                }),
                candidate
                    .brier
                    .map_or_else(String::new, |value| format!("{value:.12}")),
                candidate.reason.as_deref().unwrap_or(""),
            ));
        }
    }
    if rows.is_empty() {
        return Ok(0);
    }
    let mut file = OpenOptions::new()
        .append(true)
        .open(&path)
        .with_context(|| format!("failed to append {}", path.display()))?;
    for row in &rows {
        writeln!(file, "{row}")?;
    }
    file.sync_all()?;
    Ok(rows.len())
}

fn load_terminal_keys(path: &Path) -> anyhow::Result<BTreeSet<String>> {
    let file = fs::File::open(path)
        .with_context(|| format!("failed to read M2 live events {}", path.display()))?;
    let mut lines = BufReader::new(file).lines();
    let header = lines.next().transpose()?.unwrap_or_default();
    ensure!(
        header == LIVE_EVENT_HEADER,
        "M2 live events header mismatch"
    );
    let mut keys = BTreeSet::new();
    for line in lines {
        let fields = split_csv_line(&line?);
        if fields.len() >= 3 {
            keys.insert(format!("{}:{}", fields[0], fields[2]));
        }
    }
    Ok(keys)
}

struct M2LiveUpdateLock {
    path: PathBuf,
}

impl M2LiveUpdateLock {
    fn acquire(path: &Path) -> anyhow::Result<Self> {
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path)
            .with_context(|| {
                format!(
                    "M2 live shadow update is already running: {}",
                    path.display()
                )
            })?;
        Ok(Self {
            path: path.to_path_buf(),
        })
    }
}

impl Drop for M2LiveUpdateLock {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}
