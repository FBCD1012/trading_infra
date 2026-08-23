use std::path::{Path, PathBuf};

use trading_core::{
    candidate_protocol::CandidateInputProtocol,
    ten_minute_candidate_config::TenMinuteCandidateMiningConfig,
};
use trading_infra::path_identity::paths_refer_same_location;

use crate::{
    cross_market_probability, microstructure_freeze, poly_two_leg_report,
    ten_minute_candidates::{
        calibration::MarketSession, features as candidate_features, state as candidate_state,
    },
    ten_minute_pricing,
};

pub struct TenMinutePricingReportRequest {
    pub input: PathBuf,
    pub max_markout_lag_ms: i64,
    pub feature_version: String,
    pub protocol_hash: String,
    pub train_fraction: f64,
    pub ece_bins: usize,
    pub bootstrap_iterations: usize,
    pub output_json: PathBuf,
}

pub struct PolyTwoLegReportRequest {
    pub input: PathBuf,
    pub train_fraction: f64,
    pub ece_bins: usize,
    pub bootstrap_iterations: usize,
    pub output_json: PathBuf,
    pub research_budget_bytes: u64,
}

pub struct TenMinuteCandidateUpdateRequest {
    pub input: PathBuf,
    pub max_markout_lag_ms: i64,
    pub mining_config: TenMinuteCandidateMiningConfig,
    pub input_protocol: CandidateInputProtocol,
    pub window_id: String,
    pub window_start_ms: i64,
    pub window_end_ms: i64,
    pub finalized_at_ms: i64,
    pub state_path: PathBuf,
    pub output_json: PathBuf,
    pub fair_model_path: PathBuf,
}

pub fn run_cross_market_probability_report(path: &Path) -> anyhow::Result<()> {
    let report = cross_market_probability::build_report(path)?;
    println!("{}", cross_market_probability::format_report(&report));
    Ok(())
}

pub fn run_ten_minute_pricing_report(request: TenMinutePricingReportRequest) -> anyhow::Result<()> {
    let loaded = ten_minute_pricing::load_ten_minute_pricing_markouts_for_protocol(
        &request.input,
        request.max_markout_lag_ms,
        &request.feature_version,
        &request.protocol_hash,
    )?;
    let report = ten_minute_pricing::build_ten_minute_pricing_report(
        &loaded.accepted,
        ten_minute_pricing::TenMinutePricingReportConfig {
            train_fraction: request.train_fraction,
            ece_bins: request.ece_bins,
            bootstrap_iterations: request.bootstrap_iterations,
            ..Default::default()
        },
    )?;
    println!(
        "输入={} 接受={} 拒绝旧schema={} 迟到={} 不完整={} 合约冲突={}",
        loaded.input_rows,
        loaded.accepted.len(),
        loaded.rejected_legacy_schema,
        loaded.rejected_late,
        loaded.rejected_incomplete,
        loaded.rejected_inconsistent_contract
    );
    println!(
        "{}",
        ten_minute_pricing::format_ten_minute_pricing_report(&report)
    );
    let output_json = ten_minute_pricing::write_ten_minute_pricing_report_compressed(
        &report,
        &request.output_json,
    )?;
    println!("10分钟定价研究 JSON.GZ 已写入 {}", output_json.display());
    Ok(())
}

pub fn run_poly_two_leg_report(request: PolyTwoLegReportRequest) -> anyhow::Result<()> {
    let loaded = poly_two_leg_report::load_poly_two_leg_markouts(&request.input)?;
    let report = poly_two_leg_report::build_poly_two_leg_report(
        &loaded.rows,
        &loaded.source_files,
        poly_two_leg_report::PolyTwoLegReportConfig {
            train_fraction: request.train_fraction,
            training_event_count: None,
            ece_bins: request.ece_bins,
            bootstrap_iterations: request.bootstrap_iterations,
        },
    )?;
    println!(
        "输入={} 接受={} 拒绝={} 来源文件={}",
        loaded.input_rows,
        loaded.rows.len(),
        loaded.rejected_rows,
        loaded.source_files.len()
    );
    println!(
        "{}",
        poly_two_leg_report::format_poly_two_leg_report(&report)
    );
    let budget_root = request
        .output_json
        .parent()
        .unwrap_or_else(|| Path::new("artifacts/research_runs"));
    let output_json = poly_two_leg_report::write_poly_two_leg_report_compressed(
        &report,
        &request.output_json,
        budget_root,
        request.research_budget_bytes,
    )?;
    println!("两腿概率研究 JSON.GZ 已写入 {}", output_json.display());
    Ok(())
}

pub fn run_ten_minute_candidate_update(
    request: TenMinuteCandidateUpdateRequest,
) -> anyhow::Result<()> {
    anyhow::ensure!(
        request.mining_config.enabled,
        "ten-minute candidate mining is disabled"
    );
    anyhow::ensure!(
        !request.mining_config.auto_register_paper && !request.mining_config.auto_register_live,
        "automatic Paper or Live registration is forbidden"
    );
    let expected_protocol_hash =
        candidate_state::candidate_protocol_hash(&request.mining_config, &request.input_protocol);
    let loaded = ten_minute_pricing::load_ten_minute_pricing_markouts_for_protocol(
        &request.input,
        request.max_markout_lag_ms,
        &request.mining_config.feature_version,
        &expected_protocol_hash,
    )?;
    let observations = loaded
        .accepted
        .iter()
        .filter(|record| {
            record.sample_time_ms >= request.window_start_ms
                && record.sample_time_ms < request.window_end_ms
        })
        .filter_map(candidate_features::observation_from_record)
        .collect::<Vec<_>>();
    anyhow::ensure!(
        !observations.is_empty(),
        "ten-minute candidate window contains no complete typed observations"
    );
    let window = candidate_state::CandidateWindowUpdate {
        window_id: request.window_id,
        window_start_ms: request.window_start_ms,
        window_end_ms: request.window_end_ms,
        finalized_at_ms: request.finalized_at_ms,
        observations,
    };
    anyhow::ensure!(
        !paths_refer_same_location(&request.state_path, &request.output_json)?,
        "candidate state path and report path must be different"
    );
    anyhow::ensure!(
        !paths_refer_same_location(&request.state_path, &request.fair_model_path)?
            && !paths_refer_same_location(&request.output_json, &request.fair_model_path)?,
        "candidate state, report, and fair-model paths must be different"
    );
    let _state_lock = microstructure_freeze::acquire_freeze_state_lock(&request.state_path)?;
    let mut state = candidate_state::load_candidate_state(&request.state_path)?;
    let update = candidate_state::apply_candidate_window(
        &mut state,
        &request.mining_config,
        &request.input_protocol,
        &window,
    )?;
    candidate_state::persist_candidate_state_atomic(&request.state_path, &state)?;
    if let Some(model) = &state.fair_model {
        candidate_state::persist_fair_model_atomic(&request.fair_model_path, model)?;
    }

    let candidate_summaries = state
        .candidates
        .values()
        .map(|candidate| {
            serde_json::json!({
                "id": &candidate.id,
                "status": candidate.status,
                "frozen_at_ms": candidate.frozen_at_ms,
                "signature": &candidate.signature,
                "discovery": &candidate.discovery_at_freeze,
                "validation": &candidate.validation,
            })
        })
        .collect::<Vec<_>>();
    let report = serde_json::json!({
        "schema_version": candidate_state::CANDIDATE_STATE_SCHEMA_VERSION,
        "protocol_hash": &state.protocol_hash,
        "governance_policy_hash": &state.governance_policy_hash,
        "generated_at_ms": request.finalized_at_ms,
        "window": {
            "id": window.window_id,
            "start_ms": request.window_start_ms,
            "end_ms": request.window_end_ms,
            "finalized_at_ms": request.finalized_at_ms,
            "observations": window.observations.len(),
        },
        "input": {
            "rows": loaded.input_rows,
            "accepted": loaded.accepted.len(),
            "rejected_legacy_schema": loaded.rejected_legacy_schema,
            "rejected_late": loaded.rejected_late,
            "rejected_incomplete": loaded.rejected_incomplete,
            "rejected_inconsistent_contract": loaded.rejected_inconsistent_contract,
            "rejected_protocol_mismatch": loaded.rejected_protocol_mismatch,
            "rejected_settlement_source": loaded.rejected_settlement_source,
        },
        "update": &update,
        "bins": &state.bins,
        "fair_model": &state.fair_model,
        "model_validation": &update.model_validation,
        "drift": &state.drift,
        "discovery_count": state.discoveries.len(),
        "candidates": candidate_summaries,
        "paper_live_unchanged": true,
    });
    candidate_state::persist_candidate_report_atomic(&request.output_json, &report)?;
    let sessions = &update.calibration_readiness.session_events;
    let model_status = match (
        &state.fair_model,
        &update.model_validation,
        &update.fair_model_training_error,
    ) {
        (_, _, Some(_)) => "TrainingError",
        (Some(model), _, _) if model.shadow_actionable => "Actionable",
        (Some(_), _, _) => "Validating",
        (None, _, _) => "Provisional",
    };
    println!(
        "[TMP] window={} | calibration={}/{} span={:.1}/{}h sessions=A{}/E{}/U{} | model={} drift={:?} | tested={} frozen={} candidates={} | Paper/Live=unchanged | report={}",
        update.window_id,
        update.calibration_events,
        request.mining_config.calibration_min_events,
        update.calibration_readiness.span_hours,
        request.mining_config.calibration_min_span_hours,
        sessions
            .get(&MarketSession::Asia)
            .copied()
            .unwrap_or_default(),
        sessions
            .get(&MarketSession::Europe)
            .copied()
            .unwrap_or_default(),
        sessions
            .get(&MarketSession::Us)
            .copied()
            .unwrap_or_default(),
        model_status,
        update.drift.status,
        update.tested_candidates,
        update.newly_frozen.len(),
        update.candidate_count,
        request.output_json.display()
    );
    Ok(())
}
