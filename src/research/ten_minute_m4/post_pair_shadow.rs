use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, OpenOptions},
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
};

use anyhow::{Context, ensure};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::research::ten_minute_m2::{
    FrozenM2ProbabilityModel, M2Candidate, M2DatasetRow, load_m2_model, predict_m2_probability,
    validate_m2_model,
};

use super::{
    M4PostPairInferenceInput, M4PostPairModelSpec, M4PostPairProbabilityModel,
    predict_m4_post_pair_probability, validate_m4_post_pair_model,
};

const MAX_SNAPSHOT_AGE_MS: i64 = 2_000;
const OBSERVATION_GRACE_MS: i64 = 5_000;
const MAX_SETTLEMENT_LAG_MS: i64 = 5_000;
const MAX_STATE_EVENTS: usize = 12;
const PRICING_SCHEMA: &str = "ten_minute_pricing_sample.v4";
const MICROSTRUCTURE_SCHEMA: &str = "microstructure.v3";
pub const M4_POST_PAIR_SHADOW_SCHEMA_VERSION: &str = "ten-minute-m4-post-pair-shadow.v1";
pub const M4_POST_PAIR_SHADOW_IDENTITY_FILE: &str = "m4_post_pair_shadow_identity_v1.json";
pub const M4_POST_PAIR_SHADOW_STATE_FILE: &str = "m4_post_pair_shadow_state_v1.json";
pub const M4_POST_PAIR_SHADOW_EVENTS_FILE: &str = "m4_post_pair_shadow_events_v1.csv";
pub const M4_POST_PAIR_SHADOW_REPORT_FILE: &str = "m4_post_pair_shadow_report_v1.json";
const M4_POST_PAIR_SHADOW_LOCK_FILE: &str = "m4_post_pair_shadow_state_v1.lock";
const FUSION_MODEL_FILE: &str = "m4_post_pair_research_model_v1.json";
const TERMINAL_HEADER: &str = "event_cluster_id,window_start_ms,activated_at_ms,target_settlement_ms,settlement_time_ms,strike_price,settlement_price,up_probability,actual_up,brier,lifecycle,reason,actionable";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum M4PostPairShadowLifecycle {
    WaitingForM2,
    WaitingForM3,
    Active,
    Settled,
    NotEvaluable,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M4PostPairShadowAnchor {
    pub event_cluster_id: String,
    pub anchor_sample_time_ms: i64,
    pub window_start_ms: i64,
    pub strike_price: f64,
    pub m0_remaining_volatility_bps: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M4PostPairShadowSnapshot {
    pub observation_id: String,
    pub sample_time_ms: i64,
    pub price: f64,
    pub price_change_60s_bps: Option<f64>,
    pub price_source: String,
    pub high_confidence: bool,
    pub execution_grade: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M4PostPairShadowActivation {
    pub activated_at_ms: i64,
    pub observation_id: String,
    pub strike_price: f64,
    pub target_settlement_ms: i64,
    pub up_probability: f64,
    pub down_probability: f64,
    pub actionable: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M4PostPairShadowSettlement {
    pub observation_id: String,
    pub target_settlement_ms: i64,
    pub settlement_time_ms: i64,
    pub settlement_price: f64,
    pub lag_ms: i64,
    pub actual_up: bool,
    pub brier: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M4PostPairShadowEvent {
    pub event_cluster_id: String,
    pub window_start_ms: i64,
    pub original_strike_price: f64,
    pub m0_remaining_volatility_bps: f64,
    pub lifecycle: M4PostPairShadowLifecycle,
    pub m2_z_up_probability: Option<f64>,
    pub m2_momentum_up_probability: Option<f64>,
    pub m3_up_probability: Option<f64>,
    pub activation: Option<M4PostPairShadowActivation>,
    pub settlement: Option<M4PostPairShadowSettlement>,
    pub reason: Option<String>,
    pub actionable: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M4PostPairShadowArtifactIdentity {
    pub relative_path: PathBuf,
    pub sha256: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M4PostPairShadowIdentity {
    pub schema_version: String,
    pub identity_sha256: String,
    pub created_at_ms: i64,
    pub pricing_samples_path: PathBuf,
    pub microstructure_path: PathBuf,
    pub fusion_model: M4PostPairShadowArtifactIdentity,
    pub phase_models: BTreeMap<String, M4PostPairShadowArtifactIdentity>,
    pub actionable: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M4PostPairShadowState {
    pub schema_version: String,
    pub identity_sha256: String,
    pub updated_at_ms: i64,
    pub events: Vec<M4PostPairShadowEvent>,
    pub actionable: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M4PostPairShadowReport {
    pub schema_version: String,
    pub identity_sha256: String,
    pub updated_at_ms: i64,
    pub total_events_in_state: usize,
    pub active_events: usize,
    pub settled_events: usize,
    pub not_evaluable_events: usize,
    pub latest_event: Option<M4PostPairShadowEvent>,
    pub actionable: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct M4PostPairShadowUpdateResult {
    pub state: M4PostPairShadowState,
    pub report: M4PostPairShadowReport,
    pub appended_rows: usize,
}

pub fn initialize_m4_post_pair_shadow(
    fusion_model_path: &Path,
    phase_models_dir: &Path,
    pricing_samples_path: &Path,
    microstructure_path: &Path,
    output_dir: &Path,
    now_ms: i64,
) -> anyhow::Result<M4PostPairShadowState> {
    ensure!(now_ms > 0, "M4 shadow initialization time is invalid");
    ensure!(
        pricing_samples_path.is_file(),
        "M4 shadow pricing source is missing"
    );
    ensure!(
        microstructure_path.is_file(),
        "M4 shadow microstructure source is missing"
    );
    let fusion = super::load_m4_post_pair_research_model(fusion_model_path)?;
    validate_m4_post_pair_model(&fusion)?;
    let phase_models = load_phase_models_from(phase_models_dir)?;
    let identity_path = output_dir.join(M4_POST_PAIR_SHADOW_IDENTITY_FILE);
    ensure!(
        !identity_path.exists(),
        "refusing to overwrite M4 post-pair shadow identity"
    );
    fs::create_dir_all(output_dir.join("models"))
        .with_context(|| format!("failed to create M4 shadow output {}", output_dir.display()))?;
    let fusion_relative = PathBuf::from("models").join(FUSION_MODEL_FILE);
    write_frozen_json(&output_dir.join(&fusion_relative), &fusion)?;
    let mut phase_identities = BTreeMap::new();
    for model in phase_models {
        let relative = PathBuf::from("models").join(format!("{}.json", model.candidate.name()));
        write_frozen_json(&output_dir.join(&relative), &model)?;
        phase_identities.insert(
            model.candidate.name().to_string(),
            M4PostPairShadowArtifactIdentity {
                sha256: file_sha256(&output_dir.join(&relative))?,
                relative_path: relative,
            },
        );
    }
    let mut identity = M4PostPairShadowIdentity {
        schema_version: M4_POST_PAIR_SHADOW_SCHEMA_VERSION.to_string(),
        identity_sha256: String::new(),
        created_at_ms: now_ms,
        pricing_samples_path: pricing_samples_path.to_path_buf(),
        microstructure_path: microstructure_path.to_path_buf(),
        fusion_model: M4PostPairShadowArtifactIdentity {
            sha256: file_sha256(&output_dir.join(&fusion_relative))?,
            relative_path: fusion_relative,
        },
        phase_models: phase_identities,
        actionable: false,
    };
    identity.identity_sha256 = shadow_identity_hash(&identity)?;
    crate::storage::atomic_json::write_pretty_durable(&identity_path, &identity)?;
    let state = M4PostPairShadowState {
        schema_version: M4_POST_PAIR_SHADOW_SCHEMA_VERSION.to_string(),
        identity_sha256: identity.identity_sha256,
        updated_at_ms: now_ms,
        events: Vec::new(),
        actionable: false,
    };
    crate::storage::atomic_json::write_pretty_durable(
        &output_dir.join(M4_POST_PAIR_SHADOW_STATE_FILE),
        &state,
    )?;
    let report = build_shadow_report(&state);
    crate::storage::atomic_json::write_pretty_durable(
        &output_dir.join(M4_POST_PAIR_SHADOW_REPORT_FILE),
        &report,
    )?;
    Ok(state)
}

pub fn update_m4_post_pair_shadow(
    output_dir: &Path,
) -> anyhow::Result<M4PostPairShadowUpdateResult> {
    update_m4_post_pair_shadow_at(output_dir, Utc::now().timestamp_millis())
}

pub fn update_m4_post_pair_shadow_at(
    output_dir: &Path,
    now_ms: i64,
) -> anyhow::Result<M4PostPairShadowUpdateResult> {
    ensure!(now_ms > 0, "M4 shadow update time is invalid");
    let _lock = ShadowLock::acquire(&output_dir.join(M4_POST_PAIR_SHADOW_LOCK_FILE))?;
    let identity = load_m4_post_pair_shadow_identity(output_dir)?;
    let fusion_path = output_dir.join(&identity.fusion_model.relative_path);
    ensure!(
        file_sha256(&fusion_path)? == identity.fusion_model.sha256,
        "M4 shadow fusion artifact hash mismatch"
    );
    let fusion = super::load_m4_post_pair_research_model(&fusion_path)?;
    let phase_models = load_identity_phase_models(output_dir, &identity)?;
    let mut state = load_m4_post_pair_shadow_state(output_dir)?;
    ensure!(
        state.identity_sha256 == identity.identity_sha256,
        "M4 shadow state identity mismatch"
    );
    for anchor in load_shadow_anchors(&identity.pricing_samples_path, now_ms)? {
        if !state
            .events
            .iter()
            .any(|event| event.event_cluster_id == anchor.event_cluster_id)
        {
            state
                .events
                .push(initialize_m4_post_pair_shadow_event(anchor)?);
        }
    }
    let snapshots = load_shadow_snapshots(&identity.microstructure_path)?;
    for event in &mut state.events {
        update_m4_post_pair_shadow_event(event, now_ms, &snapshots, &phase_models, &fusion)?;
    }
    state.events.sort_by_key(|event| event.window_start_ms);
    if state.events.len() > MAX_STATE_EVENTS {
        state.events.drain(0..state.events.len() - MAX_STATE_EVENTS);
    }
    state.updated_at_ms = now_ms;
    let appended_rows = append_terminal_events(output_dir, &state.events)?;
    crate::storage::atomic_json::write_pretty_durable(
        &output_dir.join(M4_POST_PAIR_SHADOW_STATE_FILE),
        &state,
    )?;
    let report = build_shadow_report(&state);
    crate::storage::atomic_json::write_pretty_durable(
        &output_dir.join(M4_POST_PAIR_SHADOW_REPORT_FILE),
        &report,
    )?;
    Ok(M4PostPairShadowUpdateResult {
        state,
        report,
        appended_rows,
    })
}

pub fn load_m4_post_pair_shadow_identity(
    output_dir: &Path,
) -> anyhow::Result<M4PostPairShadowIdentity> {
    let path = output_dir.join(M4_POST_PAIR_SHADOW_IDENTITY_FILE);
    let identity: M4PostPairShadowIdentity = read_json(&path)?;
    ensure!(
        identity.schema_version == M4_POST_PAIR_SHADOW_SCHEMA_VERSION
            && !identity.actionable
            && identity.identity_sha256 == shadow_identity_hash(&identity)?,
        "unsupported or invalid M4 shadow identity"
    );
    Ok(identity)
}

pub fn load_m4_post_pair_shadow_state(output_dir: &Path) -> anyhow::Result<M4PostPairShadowState> {
    let path = output_dir.join(M4_POST_PAIR_SHADOW_STATE_FILE);
    let state: M4PostPairShadowState = read_json(&path)?;
    ensure!(
        state.schema_version == M4_POST_PAIR_SHADOW_SCHEMA_VERSION
            && !state.actionable
            && state.events.len() <= MAX_STATE_EVENTS
            && state.events.iter().all(|event| !event.actionable),
        "unsupported or actionable M4 shadow state"
    );
    Ok(state)
}

pub fn load_m4_post_pair_shadow_report(
    output_dir: &Path,
) -> anyhow::Result<M4PostPairShadowReport> {
    let path = output_dir.join(M4_POST_PAIR_SHADOW_REPORT_FILE);
    let report: M4PostPairShadowReport = read_json(&path)?;
    ensure!(
        report.schema_version == M4_POST_PAIR_SHADOW_SCHEMA_VERSION && !report.actionable,
        "unsupported or actionable M4 shadow report"
    );
    Ok(report)
}

pub fn initialize_m4_post_pair_shadow_event(
    anchor: M4PostPairShadowAnchor,
) -> anyhow::Result<M4PostPairShadowEvent> {
    ensure!(
        !anchor.event_cluster_id.is_empty()
            && (anchor.window_start_ms..=anchor.window_start_ms + 10_000)
                .contains(&anchor.anchor_sample_time_ms)
            && anchor.strike_price.is_finite()
            && anchor.strike_price > 0.0
            && anchor.m0_remaining_volatility_bps.is_finite()
            && anchor.m0_remaining_volatility_bps > 0.0,
        "invalid M4 post-pair shadow anchor"
    );
    Ok(M4PostPairShadowEvent {
        event_cluster_id: anchor.event_cluster_id,
        window_start_ms: anchor.window_start_ms,
        original_strike_price: anchor.strike_price,
        m0_remaining_volatility_bps: anchor.m0_remaining_volatility_bps,
        lifecycle: M4PostPairShadowLifecycle::WaitingForM2,
        m2_z_up_probability: None,
        m2_momentum_up_probability: None,
        m3_up_probability: None,
        activation: None,
        settlement: None,
        reason: None,
        actionable: false,
    })
}

pub fn update_m4_post_pair_shadow_event(
    event: &mut M4PostPairShadowEvent,
    now_ms: i64,
    snapshots: &[M4PostPairShadowSnapshot],
    phase_models: &[FrozenM2ProbabilityModel],
    fusion_model: &M4PostPairProbabilityModel,
) -> anyhow::Result<()> {
    ensure!(!event.actionable && now_ms > 0, "invalid M4 shadow update");
    validate_m4_post_pair_model(fusion_model)?;
    let model = |candidate| -> anyhow::Result<&FrozenM2ProbabilityModel> {
        let matches = phase_models
            .iter()
            .filter(|model| model.candidate == candidate)
            .collect::<Vec<_>>();
        ensure!(
            matches.len() == 1,
            "M4 shadow requires one model per phase candidate"
        );
        validate_m2_model(matches[0])?;
        Ok(matches[0])
    };
    if matches!(
        event.lifecycle,
        M4PostPairShadowLifecycle::Settled | M4PostPairShadowLifecycle::NotEvaluable
    ) {
        return Ok(());
    }

    let m2_time = event.window_start_ms + 120_000;
    if event.m2_z_up_probability.is_none() && now_ms >= m2_time {
        match causal_snapshot(snapshots, m2_time) {
            Some(snapshot) => {
                event.m2_z_up_probability =
                    Some(score_phase(event, snapshot, model(M2Candidate::M2ZOnly)?)?);
                if snapshot.price_change_60s_bps.is_some() {
                    event.m2_momentum_up_probability = Some(score_phase(
                        event,
                        snapshot,
                        model(M2Candidate::M2ZMomentum)?,
                    )?);
                }
                event.lifecycle = M4PostPairShadowLifecycle::WaitingForM3;
            }
            None if now_ms > m2_time + OBSERVATION_GRACE_MS => {
                reject(event, "missing_or_stale_m2_snapshot");
                return Ok(());
            }
            None => return Ok(()),
        }
    }

    let m3_time = event.window_start_ms + 180_000;
    if event.m3_up_probability.is_none() && now_ms >= m3_time {
        let Some(snapshot) = causal_snapshot(snapshots, m3_time) else {
            if now_ms > m3_time + OBSERVATION_GRACE_MS {
                reject(event, "missing_or_stale_m3_snapshot");
            }
            return Ok(());
        };
        event.m3_up_probability = Some(score_phase(
            event,
            snapshot,
            model(M2Candidate::M3DistanceShadow)?,
        )?);
        if requires_momentum(fusion_model.spec) && event.m2_momentum_up_probability.is_none() {
            reject(event, "missing_momentum");
            return Ok(());
        }
        let prediction = predict_m4_post_pair_probability(
            fusion_model,
            &M4PostPairInferenceInput {
                event_cluster_id: event.event_cluster_id.clone(),
                activated_at_ms: snapshot.sample_time_ms,
                m2_z_up_probability: event.m2_z_up_probability,
                m2_momentum_up_probability: event.m2_momentum_up_probability,
                m3_up_probability: event.m3_up_probability,
                actionable: false,
            },
        )?;
        event.activation = Some(M4PostPairShadowActivation {
            activated_at_ms: snapshot.sample_time_ms,
            observation_id: snapshot.observation_id.clone(),
            strike_price: snapshot.price,
            target_settlement_ms: snapshot.sample_time_ms + 600_000,
            up_probability: prediction.up_probability,
            down_probability: prediction.down_probability,
            actionable: false,
        });
        event.lifecycle = M4PostPairShadowLifecycle::Active;
    }

    if let Some(activation) = event.activation.as_ref()
        && now_ms >= activation.target_settlement_ms
    {
        let settlement = snapshots
            .iter()
            .filter(|snapshot| {
                snapshot.price_source == "AggTradeLast"
                    && (activation.target_settlement_ms
                        ..=activation.target_settlement_ms + MAX_SETTLEMENT_LAG_MS)
                        .contains(&snapshot.sample_time_ms)
            })
            .min_by_key(|snapshot| snapshot.sample_time_ms);
        if let Some(settlement) = settlement {
            let actual_up = settlement.price > activation.strike_price;
            event.settlement = Some(M4PostPairShadowSettlement {
                observation_id: settlement.observation_id.clone(),
                target_settlement_ms: activation.target_settlement_ms,
                settlement_time_ms: settlement.sample_time_ms,
                settlement_price: settlement.price,
                lag_ms: settlement.sample_time_ms - activation.target_settlement_ms,
                actual_up,
                brier: (activation.up_probability - f64::from(actual_up)).powi(2),
            });
            event.lifecycle = M4PostPairShadowLifecycle::Settled;
        } else if now_ms > activation.target_settlement_ms + MAX_SETTLEMENT_LAG_MS {
            reject(event, "late_settlement");
        }
    }
    Ok(())
}

fn causal_snapshot(
    snapshots: &[M4PostPairShadowSnapshot],
    scheduled_ms: i64,
) -> Option<&M4PostPairShadowSnapshot> {
    snapshots
        .iter()
        .filter(|snapshot| {
            snapshot.sample_time_ms <= scheduled_ms
                && scheduled_ms - snapshot.sample_time_ms <= MAX_SNAPSHOT_AGE_MS
                && snapshot.price.is_finite()
                && snapshot.price > 0.0
                && snapshot.high_confidence
                && snapshot.execution_grade
        })
        .max_by_key(|snapshot| snapshot.sample_time_ms)
}

fn score_phase(
    event: &M4PostPairShadowEvent,
    snapshot: &M4PostPairShadowSnapshot,
    model: &FrozenM2ProbabilityModel,
) -> anyhow::Result<f64> {
    let phase = model.candidate.phase();
    let distance_to_strike_bps = (snapshot.price / event.original_strike_price - 1.0) * 10_000.0;
    let z_remaining = distance_to_strike_bps
        / (event.m0_remaining_volatility_bps * (phase.remaining_secs() as f64 / 600.0).sqrt());
    let row = M2DatasetRow {
        event_cluster_id: event.event_cluster_id.clone(),
        phase,
        window_start_ms: event.window_start_ms,
        observation_time_ms: snapshot.sample_time_ms,
        observation_id: snapshot.observation_id.clone(),
        target_settlement_ms: event.window_start_ms + 600_000,
        strike_price: event.original_strike_price,
        current_price: snapshot.price,
        distance_to_strike_bps,
        m0_remaining_volatility_bps: event.m0_remaining_volatility_bps,
        remaining_secs: phase.remaining_secs(),
        z_remaining,
        price_change_60s_bps: snapshot.price_change_60s_bps,
        actual_up: false,
    };
    Ok(predict_m2_probability(model, &row)
        .with_context(|| format!("failed to score {:?} phase", model.candidate))?
        .up_probability)
}

fn requires_momentum(spec: M4PostPairModelSpec) -> bool {
    matches!(
        spec,
        M4PostPairModelSpec::M2MomentumOnly | M4PostPairModelSpec::M2MomentumAndM3
    )
}

fn reject(event: &mut M4PostPairShadowEvent, reason: &str) {
    event.lifecycle = M4PostPairShadowLifecycle::NotEvaluable;
    event.reason = Some(reason.to_string());
}

fn load_phase_models_from(dir: &Path) -> anyhow::Result<Vec<FrozenM2ProbabilityModel>> {
    M2Candidate::ALL
        .into_iter()
        .map(|candidate| load_m2_model(&dir.join(format!("{}.json", candidate.name()))))
        .collect()
}

fn load_identity_phase_models(
    output_dir: &Path,
    identity: &M4PostPairShadowIdentity,
) -> anyhow::Result<Vec<FrozenM2ProbabilityModel>> {
    M2Candidate::ALL
        .into_iter()
        .map(|candidate| {
            let artifact = identity
                .phase_models
                .get(candidate.name())
                .with_context(|| format!("M4 shadow identity is missing {}", candidate.name()))?;
            let path = output_dir.join(&artifact.relative_path);
            ensure!(
                file_sha256(&path)? == artifact.sha256,
                "M4 shadow phase artifact hash mismatch"
            );
            let model = load_m2_model(&path)?;
            ensure!(
                model.candidate == candidate,
                "M4 shadow phase model mismatch"
            );
            Ok(model)
        })
        .collect()
}

fn load_shadow_anchors(path: &Path, now_ms: i64) -> anyhow::Result<Vec<M4PostPairShadowAnchor>> {
    let (indexes, rows) = read_csv(path)?;
    require_columns(
        &indexes,
        &[
            "schema_version",
            "event_cluster_id",
            "sample_time",
            "window_start_time",
            "strike_price",
            "remaining_volatility_bps",
        ],
    )?;
    let mut anchors = BTreeMap::<String, M4PostPairShadowAnchor>::new();
    for fields in rows {
        let field = |name: &str| csv_field(&fields, &indexes, name);
        if field("schema_version") != Some(PRICING_SCHEMA) {
            continue;
        }
        let (Some(event_id), Some(sample_ms), Some(window_ms), Some(strike), Some(volatility)) = (
            field("event_cluster_id").filter(|value| !value.is_empty()),
            field("sample_time").and_then(parse_timestamp_ms),
            field("window_start_time").and_then(parse_timestamp_ms),
            field("strike_price").and_then(finite_positive),
            field("remaining_volatility_bps").and_then(finite_positive),
        ) else {
            continue;
        };
        if !(window_ms..=window_ms + 10_000).contains(&sample_ms)
            || now_ms < window_ms
            || now_ms > window_ms + 785_000
        {
            continue;
        }
        let anchor = M4PostPairShadowAnchor {
            event_cluster_id: event_id.to_string(),
            anchor_sample_time_ms: sample_ms,
            window_start_ms: window_ms,
            strike_price: strike,
            m0_remaining_volatility_bps: volatility,
        };
        match anchors.entry(event_id.to_string()) {
            std::collections::btree_map::Entry::Vacant(entry) => {
                entry.insert(anchor);
            }
            std::collections::btree_map::Entry::Occupied(mut entry) => {
                if sample_ms < entry.get().anchor_sample_time_ms {
                    entry.insert(anchor);
                }
            }
        }
    }
    Ok(anchors.into_values().collect())
}

fn load_shadow_snapshots(path: &Path) -> anyhow::Result<Vec<M4PostPairShadowSnapshot>> {
    let (indexes, rows) = read_csv(path)?;
    require_columns(
        &indexes,
        &[
            "schema_version",
            "observation_id",
            "sample_time",
            "price",
            "price_source",
            "price_change_60s_bps",
            "data_confidence",
            "execution_grade",
        ],
    )?;
    let mut snapshots = Vec::new();
    for fields in rows {
        let field = |name: &str| csv_field(&fields, &indexes, name);
        if field("schema_version") != Some(MICROSTRUCTURE_SCHEMA) {
            continue;
        }
        let (Some(id), Some(sample_time_ms), Some(price), Some(price_source)) = (
            field("observation_id").filter(|value| !value.is_empty()),
            field("sample_time").and_then(parse_timestamp_ms),
            field("price").and_then(finite_positive),
            field("price_source").filter(|value| !value.is_empty()),
        ) else {
            continue;
        };
        snapshots.push(M4PostPairShadowSnapshot {
            observation_id: id.to_string(),
            sample_time_ms,
            price,
            price_change_60s_bps: field("price_change_60s_bps")
                .and_then(|value| value.parse::<f64>().ok())
                .filter(|value| value.is_finite()),
            price_source: price_source.to_string(),
            high_confidence: field("data_confidence") == Some("High"),
            execution_grade: field("execution_grade") == Some("true"),
        });
    }
    snapshots.sort_by(|left, right| {
        left.sample_time_ms
            .cmp(&right.sample_time_ms)
            .then_with(|| left.observation_id.cmp(&right.observation_id))
    });
    Ok(snapshots)
}

fn build_shadow_report(state: &M4PostPairShadowState) -> M4PostPairShadowReport {
    M4PostPairShadowReport {
        schema_version: M4_POST_PAIR_SHADOW_SCHEMA_VERSION.to_string(),
        identity_sha256: state.identity_sha256.clone(),
        updated_at_ms: state.updated_at_ms,
        total_events_in_state: state.events.len(),
        active_events: state
            .events
            .iter()
            .filter(|event| event.lifecycle == M4PostPairShadowLifecycle::Active)
            .count(),
        settled_events: state
            .events
            .iter()
            .filter(|event| event.lifecycle == M4PostPairShadowLifecycle::Settled)
            .count(),
        not_evaluable_events: state
            .events
            .iter()
            .filter(|event| event.lifecycle == M4PostPairShadowLifecycle::NotEvaluable)
            .count(),
        latest_event: state.events.last().cloned(),
        actionable: false,
    }
}

fn append_terminal_events(
    output_dir: &Path,
    events: &[M4PostPairShadowEvent],
) -> anyhow::Result<usize> {
    let path = output_dir.join(M4_POST_PAIR_SHADOW_EVENTS_FILE);
    if !path.exists() {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)?;
        writeln!(file, "{TERMINAL_HEADER}")?;
        file.sync_all()?;
    }
    let existing = BufReader::new(fs::File::open(&path)?)
        .lines()
        .skip(1)
        .filter_map(Result::ok)
        .filter_map(|line| split_csv_line(&line).into_iter().next())
        .collect::<BTreeSet<_>>();
    let rows = events
        .iter()
        .filter(|event| {
            matches!(
                event.lifecycle,
                M4PostPairShadowLifecycle::Settled | M4PostPairShadowLifecycle::NotEvaluable
            ) && !existing.contains(&event.event_cluster_id)
        })
        .map(|event| {
            let activation = event.activation.as_ref();
            let settlement = event.settlement.as_ref();
            format!(
                "{},{},{},{},{},{},{},{},{},{},{:?},{},false",
                event.event_cluster_id,
                event.window_start_ms,
                activation.map_or_else(String::new, |value| value.activated_at_ms.to_string()),
                activation.map_or_else(String::new, |value| value.target_settlement_ms.to_string()),
                settlement.map_or_else(String::new, |value| value.settlement_time_ms.to_string()),
                activation.map_or_else(String::new, |value| format!("{:.12}", value.strike_price)),
                settlement.map_or_else(String::new, |value| format!(
                    "{:.12}",
                    value.settlement_price
                )),
                activation
                    .map_or_else(String::new, |value| format!("{:.12}", value.up_probability)),
                settlement.map_or_else(String::new, |value| value.actual_up.to_string()),
                settlement.map_or_else(String::new, |value| format!("{:.12}", value.brier)),
                event.lifecycle,
                event.reason.as_deref().unwrap_or("")
            )
        })
        .collect::<Vec<_>>();
    if !rows.is_empty() {
        let mut file = OpenOptions::new().append(true).open(&path)?;
        for row in &rows {
            writeln!(file, "{row}")?;
        }
        file.sync_all()?;
    }
    Ok(rows.len())
}

fn write_frozen_json<T: Serialize>(path: &Path, value: &T) -> anyhow::Result<()> {
    ensure!(
        !path.exists(),
        "refusing to overwrite frozen M4 shadow artifact"
    );
    crate::storage::atomic_json::write_pretty_durable(path, value)
}

fn file_sha256(path: &Path) -> anyhow::Result<String> {
    let bytes = fs::read(path).with_context(|| format!("failed to read {}", path.display()))?;
    Ok(format!("sha256:{:x}", Sha256::digest(bytes)))
}

fn shadow_identity_hash(identity: &M4PostPairShadowIdentity) -> anyhow::Result<String> {
    let mut unsigned = identity.clone();
    unsigned.identity_sha256.clear();
    Ok(format!(
        "sha256:{:x}",
        Sha256::digest(serde_json::to_vec(&unsigned)?)
    ))
}

fn read_json<T: for<'de> Deserialize<'de>>(path: &Path) -> anyhow::Result<T> {
    let bytes = fs::read(path).with_context(|| format!("failed to read {}", path.display()))?;
    serde_json::from_slice(&bytes).with_context(|| format!("invalid JSON {}", path.display()))
}

fn read_csv(path: &Path) -> anyhow::Result<(BTreeMap<String, usize>, Vec<Vec<String>>)> {
    let mut lines = BufReader::new(
        fs::File::open(path).with_context(|| format!("failed to open {}", path.display()))?,
    )
    .lines();
    let header = lines.next().transpose()?.context("CSV is empty")?;
    let indexes = split_csv_line(&header)
        .into_iter()
        .enumerate()
        .map(|(index, name)| (name, index))
        .collect();
    let rows = lines
        .map(|line| line.map(|line| split_csv_line(&line)))
        .collect::<Result<Vec<_>, _>>()?;
    Ok((indexes, rows))
}

fn require_columns(indexes: &BTreeMap<String, usize>, columns: &[&str]) -> anyhow::Result<()> {
    for column in columns {
        ensure!(indexes.contains_key(*column), "CSV missing `{column}`");
    }
    Ok(())
}

fn csv_field<'a>(
    fields: &'a [String],
    indexes: &BTreeMap<String, usize>,
    name: &str,
) -> Option<&'a str> {
    indexes
        .get(name)
        .and_then(|index| fields.get(*index))
        .map(String::as_str)
}

fn split_csv_line(line: &str) -> Vec<String> {
    let mut fields = Vec::new();
    let mut field = String::new();
    let mut chars = line.chars().peekable();
    let mut quoted = false;
    while let Some(ch) = chars.next() {
        match ch {
            '"' if quoted && chars.peek() == Some(&'"') => {
                field.push('"');
                chars.next();
            }
            '"' => quoted = !quoted,
            ',' if !quoted => {
                fields.push(field);
                field = String::new();
            }
            _ => field.push(ch),
        }
    }
    fields.push(field);
    fields
}

fn parse_timestamp_ms(value: &str) -> Option<i64> {
    DateTime::parse_from_rfc3339(value)
        .ok()
        .map(|value| value.timestamp_millis())
        .or_else(|| value.parse::<i64>().ok())
}

fn finite_positive(value: &str) -> Option<f64> {
    value
        .parse::<f64>()
        .ok()
        .filter(|value| value.is_finite() && *value > 0.0)
}

struct ShadowLock {
    path: PathBuf,
}

impl ShadowLock {
    fn acquire(path: &Path) -> anyhow::Result<Self> {
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path)
            .with_context(|| format!("M4 shadow update lock is held: {}", path.display()))?;
        Ok(Self {
            path: path.to_path_buf(),
        })
    }
}

impl Drop for ShadowLock {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}
