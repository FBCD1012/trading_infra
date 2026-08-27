use super::*;
use crate::ten_minute_path_risk_v2::{future_oos::persistence, predict_path_risk_v2_raw_live};
use anyhow::ensure;
use std::path::Path;

pub fn load_path_risk_v2_raw_state(output: &Path) -> anyhow::Result<PathRiskV2FutureOosStateV2> {
    let (identity, model) = identity::load_bundle(output)?;
    let state: PathRiskV2FutureOosStateV2 =
        layout(output).load_json(PATH_RISK_V2_RAW_STATE_FILE, "raw-only Path Risk state")?;
    validate_binding(&state, &identity)?;
    build_path_risk_v2_raw_oos_report(&state, &model.coverage_report)?;
    Ok(state)
}

pub fn load_path_risk_v2_raw_report(output: &Path) -> anyhow::Result<PathRiskV2FutureOosReportV2> {
    let (_, model) = identity::load_bundle(output)?;
    let state = load_path_risk_v2_raw_state(output)?;
    // Read-only status recomputes from authoritative state if state/report replacement was interrupted.
    build_path_risk_v2_raw_oos_report(&state, &model.coverage_report)
}

fn validate_binding(
    state: &PathRiskV2FutureOosStateV2,
    id: &PathRiskV2FutureOosIdentityV2,
) -> anyhow::Result<()> {
    ensure!(
        state.identity_sha256 == id.identity_sha256,
        "raw-only Path Risk state identity mismatch"
    );
    for event in &state.events {
        let p = &event.prediction;
        ensure!(
            p.window_start_ms >= id.oos_start_ms
                && p.window_start_ms % 600_000 == 0
                && event.record_id
                    == format!(
                        "path-v2:{}:{}",
                        p.window_start_ms,
                        format!("{:?}", p.phase).to_lowercase()
                    ),
            "raw-only Path Risk event outside frozen OOS identity"
        );
    }
    Ok(())
}

pub fn update_path_risk_v2_raw_oos_at(
    output: &Path,
    now: i64,
) -> anyhow::Result<PathRiskV2FutureOosUpdateV2> {
    // Resolve identity before acquiring a lock: never create files in a legacy/uninitialized output.
    load_path_risk_v2_raw_identity(output)?;
    let layout = layout(output);
    let _lock =
        layout.acquire_update_lock(LOCK_FILE, "Path Risk raw-only OOS update already running")?;
    let (id, model) = identity::load_bundle(output)?;
    let mut state = load_path_risk_v2_raw_state(output)?;
    ensure!(
        now >= state.updated_at_ms,
        "Path Risk OOS clock moved backwards"
    );
    ledger::recover(output, &mut state)?;
    state.updated_at_ms = now;
    validate_binding(&state, &id)?;
    build_path_risk_v2_raw_oos_report(&state, &model.coverage_report)?;
    let mut added = Vec::new();
    for feature in persistence::load_features(&id.feature_tape)? {
        if feature.window_start_ms < id.oos_start_ms
            || state
                .events
                .iter()
                .any(|e| e.record_id == feature.record_id)
        {
            continue;
        }
        ensure!(
            now >= feature.scheduled_observation_ms
                && now - feature.scheduled_observation_ms <= 30_000,
            "Path Risk feature {} is not a live prediction",
            feature.record_id
        );
        let prediction = predict_path_risk_v2_raw_live(&model, &feature.live_input()?)?;
        let event = PathRiskV2FutureOosEventV2 {
            record_id: feature.record_id,
            predicted_at_ms: now,
            prediction,
            settlement: None,
            actionable: false,
        };
        added.push(event.clone());
        state.events.push(event);
    }
    validate_binding(&state, &id)?;
    let report = build_path_risk_v2_raw_oos_report(&state, &model.coverage_report)?;
    // Prediction WAL is durable before either state or label reads; recovery never re-infers.
    ledger::append(output, &added)?;
    layout.persist_json_pair((&state, "state"), (&report, "report"))?;
    let settlements = persistence::load_settlements(&id.settlement_tape)?;
    let mut added_settlements = 0;
    for event in &mut state.events {
        if event.settlement.is_some() {
            continue;
        }
        if let Some(settlement) = settlements.iter().find(|s| s.record_id == event.record_id) {
            let p = &event.prediction;
            ensure!(
                settlement.window_start_ms == p.window_start_ms
                    && settlement.phase == p.phase
                    && settlement.observation_time_ms == p.observation_time_ms
                    && settlement.target_settlement_ms == p.target_settlement_ms,
                "Path Risk settlement identity mismatch for {}",
                event.record_id
            );
            event.settlement = Some(settlement.value.clone());
            added_settlements += 1;
        }
    }
    state
        .events
        .sort_by_key(|e| (e.prediction.window_start_ms, e.prediction.phase));
    let report = build_path_risk_v2_raw_oos_report(&state, &model.coverage_report)?;
    layout.persist_json_pair((&state, "state"), (&report, "report"))?;
    Ok(PathRiskV2FutureOosUpdateV2 {
        state,
        report,
        added_predictions: added.len(),
        added_settlements,
    })
}
