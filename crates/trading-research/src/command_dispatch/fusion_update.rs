use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

use anyhow::Context;
use trading_core::{
    cross_market_fusion_config::CrossMarketFusionGovernanceConfig,
    poly_markov::FrozenPolyMarkovModelV1, poly_two_leg_time::SamplePhase,
};

use crate::{
    command_cli::FusionDatasetArg, cross_market_fusion_state, cross_market_fusion_training,
    poly_two_leg_report,
};

pub struct CrossMarketFusionUpdateRequest {
    pub input: PathBuf,
    pub governance: CrossMarketFusionGovernanceConfig,
    pub dataset: FusionDatasetArg,
    pub window_id: String,
    pub window_start_ms: i64,
    pub window_end_ms: i64,
    pub finalized_at_ms: i64,
    pub state_path: PathBuf,
    pub output_json: Option<PathBuf>,
    pub markov_model_path: PathBuf,
    pub fusion_model_path: PathBuf,
}

pub fn run_cross_market_fusion_update(
    request: CrossMarketFusionUpdateRequest,
) -> anyhow::Result<()> {
    let governance = &request.governance;
    anyhow::ensure!(
        governance.enabled,
        "cross-market fusion governance is disabled"
    );
    anyhow::ensure!(
        !governance.auto_register_paper && !governance.auto_register_live,
        "automatic Paper or Live registration is forbidden"
    );
    let loaded = poly_two_leg_report::load_poly_two_leg_markouts(&request.input)?;
    let window_rows = loaded
        .rows
        .iter()
        .filter(|row| {
            row.sample_time_ms >= request.window_start_ms
                && row.sample_time_ms < request.window_end_ms
        })
        .cloned()
        .collect::<Vec<_>>();
    let expected_event_ids = complete_timed_poly_event_ids(
        &window_rows,
        &expected_poly_two_leg_event_ids(request.window_start_ms, request.window_end_ms)?,
    );
    anyhow::ensure!(
        !expected_event_ids.is_empty(),
        "fusion window has no complete timely event phases"
    );
    let rows = window_rows
        .into_iter()
        .filter(|row| row.timely && expected_event_ids.contains(&row.event_cluster_id))
        .collect::<Vec<_>>();
    let observations = rows
        .iter()
        .filter_map(|row| {
            parse_sample_phase(&row.sample_phase).map(|phase| {
                cross_market_fusion_state::FusionGovernanceObservation {
                    event_id: row.event_cluster_id.clone(),
                    sample_time_ms: row.sample_time_ms,
                    phase,
                }
            })
        })
        .collect::<Vec<_>>();
    anyhow::ensure!(
        observations.len() == rows.len(),
        "fusion window contains an unsupported sample phase"
    );
    let mut versions = cross_market_fusion_state::FusionVersionBinding {
        markov_model_version: single_channel_version(&rows, |row| &row.markov_model_version),
        binance_model_version: single_channel_version(&rows, |row| &row.binance_model_version),
        fusion_model_version: single_channel_version(&rows, |row| &row.fusion_model_version),
        feature_version: "poly-two-leg-context-v3-anchor".to_string(),
        time_protocol_version: "poly-two-leg-time-v1".to_string(),
        payout_version: "event-contract-0.8--1.v1".to_string(),
        sample_schema_version: "poly_two_leg_sample.v2".to_string(),
        markout_schema_version: "poly_two_leg_markout.v2".to_string(),
    };
    let _state_lock = cross_market_fusion_state::acquire_fusion_state_lock(&request.state_path)?;
    let mut state = cross_market_fusion_state::load_fusion_state(&request.state_path)?;
    let dataset = match request.dataset {
        FusionDatasetArg::Auto => {
            if matches!(
                state.stage,
                cross_market_fusion_state::FusionGovernanceStage::CollectingCalibration
                    | cross_market_fusion_state::FusionGovernanceStage::MarkovFrozen
                    | cross_market_fusion_state::FusionGovernanceStage::FusionTraining
            ) {
                cross_market_fusion_state::FusionDataset::Calibration
            } else {
                cross_market_fusion_state::FusionDataset::FutureValidation
            }
        }
        FusionDatasetArg::Calibration => cross_market_fusion_state::FusionDataset::Calibration,
        FusionDatasetArg::FutureValidation => {
            cross_market_fusion_state::FusionDataset::FutureValidation
        }
    };
    if dataset == cross_market_fusion_state::FusionDataset::Calibration
        && let Some(binding) = &state.version_binding
    {
        versions.markov_model_version = binding.markov_model_version.clone();
        versions.binance_model_version = binding.binance_model_version.clone();
        versions.fusion_model_version = binding.fusion_model_version.clone();
    }
    let mut calibration_ids = state
        .calibration_events
        .keys()
        .cloned()
        .collect::<BTreeSet<_>>();
    let mut validation_ids = state.validation_events.clone();
    match dataset {
        cross_market_fusion_state::FusionDataset::Calibration => {
            calibration_ids.extend(expected_event_ids.iter().cloned());
        }
        cross_market_fusion_state::FusionDataset::FutureValidation => {
            validation_ids.extend(expected_event_ids.iter().cloned());
        }
    }
    let evidence = if dataset == cross_market_fusion_state::FusionDataset::FutureValidation {
        anyhow::ensure!(
            !calibration_ids.is_empty() && !validation_ids.is_empty(),
            "future validation requires frozen calibration and future event IDs"
        );
        let mut governance_rows = loaded
            .rows
            .iter()
            .filter(|row| {
                calibration_ids.contains(&row.event_cluster_id)
                    || validation_ids.contains(&row.event_cluster_id)
            })
            .cloned()
            .collect::<Vec<_>>();
        if let Ok(markov) = load_frozen_poly_markov_model(&request.markov_model_path) {
            cross_market_fusion_training::replay_prior_poly_projections(
                &mut governance_rows,
                &markov,
            );
        }
        let calibration_through_ms = governance_rows
            .iter()
            .filter(|row| calibration_ids.contains(&row.event_cluster_id))
            .map(|row| row.target_markout_ms)
            .max()
            .context("calibration rows are missing from the fusion report")?;
        let validation_from_ms = governance_rows
            .iter()
            .filter(|row| validation_ids.contains(&row.event_cluster_id))
            .map(|row| row.sample_time_ms)
            .min()
            .context("future rows are missing from the fusion report")?;
        anyhow::ensure!(
            calibration_through_ms < validation_from_ms,
            "fusion calibration settlement is not strictly prior to future validation"
        );
        let research_report = poly_two_leg_report::build_poly_two_leg_report(
            &governance_rows,
            &loaded.source_files,
            poly_two_leg_report::PolyTwoLegReportConfig {
                train_fraction: 0.0,
                training_event_count: Some(calibration_ids.len()),
                ece_bins: 10,
                bootstrap_iterations: 2_000,
            },
        )?;
        Some(cross_market_fusion_state::FusionValidationEvidence {
            eligible_fused_events: research_report.fused_metrics.independent_events,
            eligible_action_events: research_report.actionable_events,
            eligible_complete_windows: research_report.two_hour_windows,
            fused_ece: research_report.fused_metrics.ece,
            fused_brier: research_report.fused_metrics.brier,
            benchmark_brier: BTreeMap::from_iter(
                [
                    research_report
                        .poly_metrics
                        .brier
                        .map(|value| ("poly_only".to_string(), value)),
                    research_report
                        .binance_metrics
                        .brier
                        .map(|value| ("binance_only".to_string(), value)),
                    research_report
                        .base_rate_metrics
                        .brier
                        .map(|value| ("base_rate".to_string(), value)),
                    research_report
                        .logistic_metrics
                        .brier
                        .map(|value| ("logistic".to_string(), value)),
                ]
                .into_iter()
                .flatten(),
            ),
            event_payoff_ev_ci_lower_r: research_report.condition_ev_ci_lower_r,
            edge_vs_baseline_ci_lower_r: research_report.edge_ci_lower_r,
            positive_edge_window_ratio: research_report.positive_edge_window_ratio,
            drift_detected: channel_versions_are_mixed(&rows),
        })
    } else {
        None
    };
    let update = cross_market_fusion_state::FusionWindowUpdate {
        window_id: request.window_id,
        window_start_ms: request.window_start_ms,
        window_end_ms: request.window_end_ms,
        finalized_at_ms: request.finalized_at_ms,
        dataset,
        expected_event_ids,
        observations,
        evidence,
        versions,
    };
    let mut report =
        cross_market_fusion_state::apply_fusion_window(&mut state, governance, &update)?;
    if report.stage == cross_market_fusion_state::FusionGovernanceStage::MarkovFrozen {
        let calibration_rows = loaded
            .rows
            .iter()
            .filter(|row| state.calibration_events.contains_key(&row.event_cluster_id))
            .cloned()
            .collect::<Vec<_>>();
        let readiness = cross_market_fusion_training::cross_market_model_suite_readiness(
            &calibration_rows,
            0.70,
        )?;
        if !readiness.blockers.is_empty() {
            println!(
                "[融合训练][等待] Markov原始事件={} | Fusion完整事件={} | blockers={}",
                readiness.raw_complete_events,
                readiness.fusion_complete_events,
                readiness.blockers.join(";")
            );
            report = cross_market_fusion_state::wait_for_fusion_training_inputs(
                &mut state,
                readiness.blockers,
            )?;
        } else {
            let suite = cross_market_fusion_training::train_cross_market_model_suite(
                &calibration_rows,
                0.70,
            )?;
            cross_market_fusion_training::persist_cross_market_model_suite(
                &suite,
                &request.markov_model_path,
                &request.fusion_model_path,
            )?;
            let binance_model_version =
                single_channel_version(&calibration_rows, |row| &row.binance_model_version);
            anyhow::ensure!(
                binance_model_version != "unavailable"
                    && !binance_model_version.starts_with("mixed:"),
                "calibration rows do not bind one frozen Binance fair model"
            );
            report = cross_market_fusion_state::activate_frozen_fusion_models(
                &mut state,
                suite.markov.model_version.clone(),
                binance_model_version,
                suite.fusion.model_version.clone(),
            )?;
            println!(
                "[融合训练] Markov事件={} | Fusion事件={} | models=Research-only",
                suite.markov_training_events, suite.fusion_training_events
            );
        }
    }
    cross_market_fusion_state::persist_fusion_state_atomic(&request.state_path, &state)?;
    if let Some(output_json) = request.output_json {
        cross_market_fusion_state::persist_fusion_report_atomic(&output_json, &report)?;
    }
    println!(
        "[融合治理] stage={:?} | calibration={} | future={} | windows={} | Paper/Live=false | blockers={}",
        report.stage,
        report.calibration_events,
        report.validation_events,
        report.complete_validation_windows,
        if report.blockers.is_empty() {
            "none".to_string()
        } else {
            report.blockers.join(";")
        }
    );
    Ok(())
}

fn load_frozen_poly_markov_model(path: &Path) -> anyhow::Result<FrozenPolyMarkovModelV1> {
    let model: FrozenPolyMarkovModelV1 = trading_infra::storage::atomic_json::read(path)
        .with_context(|| format!("failed to load Poly Markov model {}", path.display()))?;
    model.validate()?;
    Ok(model)
}

fn parse_sample_phase(value: &str) -> Option<SamplePhase> {
    match value {
        "M0" | "m0" => Some(SamplePhase::M0),
        "M3" | "m3" => Some(SamplePhase::M3),
        "M5" | "m5" => Some(SamplePhase::M5),
        "M8" | "m8" => Some(SamplePhase::M8),
        _ => None,
    }
}

fn expected_poly_two_leg_event_ids(
    window_start_ms: i64,
    window_end_ms: i64,
) -> anyhow::Result<BTreeSet<String>> {
    const EVENT_MS: i64 = 600_000;
    anyhow::ensure!(
        window_end_ms - window_start_ms == 7_200_000,
        "cross-market fusion window must be exactly two hours"
    );
    anyhow::ensure!(
        window_start_ms.rem_euclid(EVENT_MS) == 0 && window_end_ms.rem_euclid(EVENT_MS) == 0,
        "cross-market fusion window must align to the ten-minute event grid"
    );
    Ok((window_start_ms..window_end_ms)
        .step_by(EVENT_MS as usize)
        .map(|event_start_ms| format!("poly-two-leg-event-v1-{event_start_ms}"))
        .collect())
}

fn complete_timed_poly_event_ids(
    rows: &[poly_two_leg_report::PolyTwoLegReportRow],
    expected_event_ids: &BTreeSet<String>,
) -> BTreeSet<String> {
    let expected_phases = BTreeSet::from([
        SamplePhase::M0,
        SamplePhase::M3,
        SamplePhase::M5,
        SamplePhase::M8,
    ]);
    expected_event_ids
        .iter()
        .filter(|event_id| {
            let phases = rows
                .iter()
                .filter(|row| row.timely && &row.event_cluster_id == *event_id)
                .filter_map(|row| parse_sample_phase(&row.sample_phase))
                .collect::<BTreeSet<_>>();
            phases == expected_phases
        })
        .cloned()
        .collect()
}

fn single_channel_version(
    rows: &[poly_two_leg_report::PolyTwoLegReportRow],
    select: impl Fn(&poly_two_leg_report::PolyTwoLegReportRow) -> &str,
) -> String {
    let versions = rows
        .iter()
        .map(select)
        .filter(|value| !value.is_empty())
        .collect::<BTreeSet<_>>();
    match versions.len() {
        0 => "unavailable".to_string(),
        1 => versions
            .into_iter()
            .next()
            .unwrap_or("unavailable")
            .to_string(),
        _ => format!(
            "mixed:{}",
            versions.into_iter().collect::<Vec<_>>().join("+")
        ),
    }
}

fn channel_versions_are_mixed(rows: &[poly_two_leg_report::PolyTwoLegReportRow]) -> bool {
    [
        single_channel_version(rows, |row| &row.markov_model_version),
        single_channel_version(rows, |row| &row.binance_model_version),
        single_channel_version(rows, |row| &row.fusion_model_version),
    ]
    .iter()
    .any(|version| version.starts_with("mixed:"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn complete_timed_poly_event_ids_skips_late_events() {
        let complete_event = "poly-two-leg-event-v1-complete";
        let late_event = "poly-two-leg-event-v1-late";
        let mut rows = Vec::new();
        for phase in ["M0", "M3", "M5", "M8"] {
            rows.push(
                poly_two_leg_report::PolyTwoLegReportRow::from_complete_event(
                    complete_event,
                    phase,
                    1_000,
                    true,
                    0.5,
                    0.5,
                    0.5,
                ),
            );
            let mut late = poly_two_leg_report::PolyTwoLegReportRow::from_complete_event(
                late_event, phase, 1_000, true, 0.5, 0.5, 0.5,
            );
            late.timely = false;
            rows.push(late);
        }
        let expected = BTreeSet::from([complete_event.to_string(), late_event.to_string()]);

        assert_eq!(
            complete_timed_poly_event_ids(&rows, &expected),
            BTreeSet::from([complete_event.to_string()])
        );
    }
}
