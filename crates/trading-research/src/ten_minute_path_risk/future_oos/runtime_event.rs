use super::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PathRiskLiveLifecycle {
    WaitingForObservation,
    Predicted,
    Settled,
    NotEvaluable,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PathRiskLiveAnchor {
    pub window_id: String,
    pub anchor_sample_time_ms: i64,
    pub window_start_ms: i64,
    pub target_settlement_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PathRiskLiveSnapshot {
    pub observation_id: String,
    pub sample_time_ms: i64,
    pub price: f64,
    pub price_source: String,
    pub high_confidence: bool,
    pub execution_grade: bool,
    pub feature_values: Vec<Option<f64>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PathRiskRuntimePrediction {
    pub scheduled_observation_ms: i64,
    pub predicted_at_ms: i64,
    pub snapshot_time_ms: i64,
    pub snapshot_age_ms: i64,
    pub observation_id: String,
    pub observation_price: f64,
    pub distribution: PathDistributionPrediction,
    pub actionable: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PathRiskRuntimeSettlement {
    pub settled_at_ms: i64,
    pub max_up_bps: f64,
    pub max_down_bps: f64,
    pub max_up_offset_ms: i64,
    pub max_down_offset_ms: i64,
    pub first_material_side: String,
    pub upper_p50_covered: bool,
    pub upper_p80_covered: bool,
    pub upper_p95_covered: bool,
    pub lower_p50_covered: bool,
    pub lower_p80_covered: bool,
    pub lower_p95_covered: bool,
    pub actionable: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PathRiskRuntimePhaseState {
    pub phase: PathRiskPhase,
    pub lifecycle: PathRiskLiveLifecycle,
    pub scheduled_observation_ms: i64,
    pub prediction: Option<PathRiskRuntimePrediction>,
    pub settlement: Option<PathRiskRuntimeSettlement>,
    pub reason: Option<String>,
    pub actionable: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PathRiskRuntimeEvent {
    pub schema_version: String,
    pub window_id: String,
    pub anchor_sample_time_ms: i64,
    pub window_start_ms: i64,
    pub target_settlement_ms: i64,
    pub phases: BTreeMap<PathRiskPhase, PathRiskRuntimePhaseState>,
    pub actionable: bool,
}

pub fn initialize_path_risk_runtime_event(
    anchor: PathRiskLiveAnchor,
    model: &FrozenPathRiskModel,
) -> anyhow::Result<PathRiskRuntimeEvent> {
    validate_path_risk_model(model)?;
    ensure!(
        !anchor.window_id.is_empty(),
        "PathRisk live window id is empty"
    );
    ensure!(
        anchor.target_settlement_ms == anchor.window_start_ms + 600_000,
        "PathRisk live target is not a ten-minute boundary"
    );
    ensure!(
        (anchor.window_start_ms..=anchor.window_start_ms + 10_000)
            .contains(&anchor.anchor_sample_time_ms),
        "PathRisk live anchor is not causal"
    );
    ensure!(
        anchor.window_start_ms > model.training_cutoff_ms,
        "PathRisk live event is not strictly post-cutoff"
    );
    ensure!(
        PathRiskPhase::ALL.iter().all(|phase| model
            .phase_models
            .iter()
            .any(|phase_model| phase_model.phase == *phase)),
        "PathRisk live model must contain both fixed phases"
    );
    let phases = PathRiskPhase::ALL
        .into_iter()
        .map(|phase| {
            (
                phase,
                PathRiskRuntimePhaseState {
                    phase,
                    lifecycle: PathRiskLiveLifecycle::WaitingForObservation,
                    scheduled_observation_ms: anchor.window_start_ms + phase.elapsed_ms(),
                    prediction: None,
                    settlement: None,
                    reason: None,
                    actionable: false,
                },
            )
        })
        .collect();
    Ok(PathRiskRuntimeEvent {
        schema_version: PATH_RISK_RUNTIME_SCHEMA_VERSION.into(),
        window_id: anchor.window_id,
        anchor_sample_time_ms: anchor.anchor_sample_time_ms,
        window_start_ms: anchor.window_start_ms,
        target_settlement_ms: anchor.target_settlement_ms,
        phases,
        actionable: false,
    })
}

pub fn advance_path_risk_runtime_event(
    event: &mut PathRiskRuntimeEvent,
    now_ms: i64,
    snapshots: &[PathRiskLiveSnapshot],
    model: &FrozenPathRiskModel,
    max_snapshot_age_ms: i64,
    observation_grace_ms: i64,
) -> anyhow::Result<usize> {
    validate_path_risk_model(model)?;
    advance_path_risk_runtime_event_with(
        event,
        now_ms,
        snapshots,
        max_snapshot_age_ms,
        observation_grace_ms,
        |phase, values| predict_path_distribution(model, phase, values),
    )
}

pub fn advance_path_risk_structural_runtime_event(
    event: &mut PathRiskRuntimeEvent,
    now_ms: i64,
    snapshots: &[PathRiskLiveSnapshot],
    candidate: &PathRiskStructuralCandidateOutput,
    max_snapshot_age_ms: i64,
    observation_grace_ms: i64,
) -> anyhow::Result<usize> {
    ensure!(
        candidate.kind == PathRiskVariantKind::Shape
            && candidate.recipe.kind == PathRiskVariantKind::Shape
            && candidate.blockers.is_empty()
            && candidate.model.blockers.is_empty(),
        "PathRisk structural runtime requires a passed Shape candidate"
    );
    validate_path_risk_model(&candidate.model)?;
    let raw_names = super::super::PATH_RISK_FEATURE_NAMES
        .iter()
        .map(|name| (*name).to_string())
        .collect::<Vec<_>>();
    advance_path_risk_runtime_event_with(
        event,
        now_ms,
        snapshots,
        max_snapshot_age_ms,
        observation_grace_ms,
        |phase, values| {
            predict_path_risk_structural_candidate(candidate, phase, &raw_names, values)
        },
    )
}

fn advance_path_risk_runtime_event_with<F>(
    event: &mut PathRiskRuntimeEvent,
    now_ms: i64,
    snapshots: &[PathRiskLiveSnapshot],
    max_snapshot_age_ms: i64,
    observation_grace_ms: i64,
    mut predict: F,
) -> anyhow::Result<usize>
where
    F: FnMut(PathRiskPhase, &[Option<f64>]) -> anyhow::Result<PathDistributionPrediction>,
{
    validate_runtime_event(event)?;
    ensure!(
        max_snapshot_age_ms >= 0 && observation_grace_ms >= 0,
        "PathRisk live tolerances are invalid"
    );
    let mut added = 0;
    for phase in PathRiskPhase::ALL {
        let state = event
            .phases
            .get(&phase)
            .with_context(|| format!("PathRisk runtime is missing phase {phase:?}"))?;
        if state.prediction.is_some()
            || state.lifecycle == PathRiskLiveLifecycle::NotEvaluable
            || now_ms < state.scheduled_observation_ms
        {
            continue;
        }
        let scheduled_ms = state.scheduled_observation_ms;
        let latest = snapshots
            .iter()
            .filter(|snapshot| snapshot.sample_time_ms <= scheduled_ms)
            .max_by_key(|snapshot| snapshot.sample_time_ms);
        let Some(snapshot) = latest else {
            reject_after_grace(
                event,
                phase,
                now_ms,
                observation_grace_ms,
                "missing_causal_snapshot",
            );
            continue;
        };
        if scheduled_ms - snapshot.sample_time_ms > max_snapshot_age_ms {
            reject_after_grace(event, phase, now_ms, observation_grace_ms, "stale_snapshot");
            continue;
        }
        if snapshot.price_source != "AggTradeLast" {
            reject_after_grace(
                event,
                phase,
                now_ms,
                observation_grace_ms,
                "unsupported_price_source",
            );
            continue;
        }
        if !snapshot.high_confidence || !snapshot.execution_grade {
            reject_after_grace(
                event,
                phase,
                now_ms,
                observation_grace_ms,
                "snapshot_not_high_quality",
            );
            continue;
        }
        ensure!(
            snapshot.price.is_finite() && snapshot.price > 0.0,
            "PathRisk live snapshot price is invalid"
        );
        let distribution = predict(phase, &snapshot.feature_values)?;
        let state = event
            .phases
            .get_mut(&phase)
            .expect("PathRisk phase checked above");
        state.lifecycle = PathRiskLiveLifecycle::Predicted;
        state.prediction = Some(PathRiskRuntimePrediction {
            scheduled_observation_ms: scheduled_ms,
            predicted_at_ms: now_ms,
            snapshot_time_ms: snapshot.sample_time_ms,
            snapshot_age_ms: scheduled_ms - snapshot.sample_time_ms,
            observation_id: snapshot.observation_id.clone(),
            observation_price: snapshot.price,
            distribution,
            actionable: false,
        });
        added += 1;
    }
    Ok(added)
}

pub fn settle_path_risk_runtime_event(
    event: &mut PathRiskRuntimeEvent,
    rows: &[PathRiskDatasetRow],
) -> anyhow::Result<usize> {
    validate_runtime_event(event)?;
    let mut added = 0;
    for phase in PathRiskPhase::ALL {
        let state = event
            .phases
            .get(&phase)
            .with_context(|| format!("PathRisk runtime is missing phase {phase:?}"))?;
        let Some(prediction) = state.prediction.as_ref() else {
            continue;
        };
        if state.settlement.is_some() {
            continue;
        }
        let Some(row) = rows.iter().find(|row| {
            row.window_id == event.window_id
                && row.phase == phase
                && row.observation_id == prediction.observation_id
        }) else {
            continue;
        };
        ensure!(
            !row.actionable,
            "PathRisk actual row must be non-actionable"
        );
        let material = prediction.distribution.material_move_bps;
        let upper = prediction.distribution.upper_excursion.clone();
        let lower = prediction.distribution.lower_excursion.clone();
        let first_material_side = first_material_side(row, material);
        let state = event
            .phases
            .get_mut(&phase)
            .expect("PathRisk phase checked above");
        state.lifecycle = PathRiskLiveLifecycle::Settled;
        state.settlement = Some(PathRiskRuntimeSettlement {
            settled_at_ms: row.target_settlement_ms,
            max_up_bps: row.max_up_bps,
            max_down_bps: row.max_down_bps,
            max_up_offset_ms: row.max_up_offset_ms,
            max_down_offset_ms: row.max_down_offset_ms,
            first_material_side,
            upper_p50_covered: row.max_up_bps <= upper.p50,
            upper_p80_covered: row.max_up_bps <= upper.p80,
            upper_p95_covered: row.max_up_bps <= upper.p95,
            lower_p50_covered: row.max_down_bps <= lower.p50,
            lower_p80_covered: row.max_down_bps <= lower.p80,
            lower_p95_covered: row.max_down_bps <= lower.p95,
            actionable: false,
        });
        added += 1;
    }
    Ok(added)
}

fn reject_after_grace(
    event: &mut PathRiskRuntimeEvent,
    phase: PathRiskPhase,
    now_ms: i64,
    grace_ms: i64,
    reason: &str,
) {
    let state = event
        .phases
        .get_mut(&phase)
        .expect("PathRisk phase checked above");
    if now_ms > state.scheduled_observation_ms + grace_ms {
        state.lifecycle = PathRiskLiveLifecycle::NotEvaluable;
        state.reason = Some(reason.into());
    }
}

fn first_material_side(row: &PathRiskDatasetRow, material_move_bps: f64) -> String {
    for point in &row.path_points {
        if point.return_bps >= material_move_bps {
            return "upper".into();
        }
        if point.return_bps <= -material_move_bps {
            return "lower".into();
        }
    }
    "neither".into()
}

pub(super) fn validate_runtime_event(event: &PathRiskRuntimeEvent) -> anyhow::Result<()> {
    ensure!(
        event.schema_version == PATH_RISK_RUNTIME_SCHEMA_VERSION && !event.actionable,
        "unsupported or actionable PathRisk runtime event"
    );
    ensure!(
        event.phases.values().all(|state| {
            !state.actionable
                && state
                    .prediction
                    .as_ref()
                    .is_none_or(|prediction| !prediction.actionable)
                && state
                    .settlement
                    .as_ref()
                    .is_none_or(|settlement| !settlement.actionable)
        }),
        "PathRisk runtime contains actionable output"
    );
    Ok(())
}

pub(super) fn load_latest_path_risk_anchor(
    samples_path: &Path,
    now_ms: i64,
) -> anyhow::Result<Option<PathRiskLiveAnchor>> {
    let file = fs::File::open(samples_path)
        .with_context(|| format!("failed to open {}", samples_path.display()))?;
    let mut lines = BufReader::new(file).lines();
    let header = lines
        .next()
        .transpose()?
        .context("PathRisk samples CSV is empty")?;
    let indexes = csv_indexes(&header);
    for required in [
        "schema_version",
        "event_cluster_id",
        "sample_time",
        "window_start_time",
        "target_settlement_time",
    ] {
        ensure!(
            indexes.contains_key(required),
            "PathRisk samples CSV missing `{required}`"
        );
    }
    let mut anchors = BTreeMap::<String, PathRiskLiveAnchor>::new();
    for line in lines {
        let fields = split_csv_line(&line?);
        let field = |name: &str| csv_field(&fields, &indexes, name);
        if field("schema_version") != Some(TEN_MINUTE_SAMPLE_SCHEMA) {
            continue;
        }
        let (Some(window_id), Some(anchor_sample_time_ms), Some(window_start_ms), Some(target_ms)) = (
            field("event_cluster_id").filter(|value| !value.is_empty()),
            field("sample_time").and_then(parse_timestamp_ms),
            field("window_start_time").and_then(parse_timestamp_ms),
            field("target_settlement_time").and_then(parse_timestamp_ms),
        ) else {
            continue;
        };
        if target_ms != window_start_ms + 600_000
            || !(window_start_ms..=window_start_ms + 10_000).contains(&anchor_sample_time_ms)
            || window_start_ms > now_ms
            || now_ms > target_ms + 5_000
        {
            continue;
        }
        let anchor = PathRiskLiveAnchor {
            window_id: window_id.into(),
            anchor_sample_time_ms,
            window_start_ms,
            target_settlement_ms: target_ms,
        };
        anchors
            .entry(window_id.into())
            .and_modify(|existing| {
                if anchor.anchor_sample_time_ms < existing.anchor_sample_time_ms {
                    *existing = anchor.clone();
                }
            })
            .or_insert(anchor);
    }
    Ok(anchors
        .into_values()
        .max_by_key(|anchor| anchor.window_start_ms))
}
