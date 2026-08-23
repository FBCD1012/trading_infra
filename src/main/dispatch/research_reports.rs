use super::*;

pub(super) fn dispatch(command: Command) -> anyhow::Result<()> {
    match command {
        Command::CrossMarketProbabilityReport { config, path } => {
            let config = load_required_config(&config)?;
            let path = path.unwrap_or_else(|| {
                PathBuf::from(&config.cross_market_probability.signals_csv_path)
            });
            command_dispatch::reports::run_cross_market_probability_report(&path)?;
        }
        Command::TenMinutePricingReport {
            config,
            path,
            train_fraction,
            ece_bins,
            bootstrap_iterations,
            output_json,
        } => {
            let config = load_required_config(&config)?;
            let input_protocol = config.ten_minute_pricing.candidate_input_protocol();
            let expected_protocol_hash = candidate_state::candidate_protocol_hash(
                &config.ten_minute_candidate_mining,
                &input_protocol,
            );
            let path =
                path.unwrap_or_else(|| PathBuf::from(&config.ten_minute_pricing.markouts_path));
            let output_json = output_json.unwrap_or_else(|| {
                render_research_output_path(
                    &config.research_outputs.ten_minute_pricing_report_template,
                    None,
                    None,
                )
            });
            command_dispatch::reports::run_ten_minute_pricing_report(
                command_dispatch::reports::TenMinutePricingReportRequest {
                    input: path,
                    max_markout_lag_ms: config.ten_minute_pricing.max_markout_lag_ms,
                    feature_version: config.ten_minute_candidate_mining.feature_version.clone(),
                    protocol_hash: expected_protocol_hash,
                    train_fraction,
                    ece_bins,
                    bootstrap_iterations,
                    output_json,
                },
            )?;
        }
        Command::PolyTwoLegReport {
            config,
            path,
            train_fraction,
            ece_bins,
            bootstrap_iterations,
            output_json,
        } => {
            let config = load_required_config(&config)?;
            let path =
                path.unwrap_or_else(|| PathBuf::from(&config.poly_two_leg_research.markouts_path));
            let output_json = output_json.unwrap_or_else(|| {
                render_research_output_path(
                    &config.research_outputs.poly_two_leg_report_template,
                    None,
                    None,
                )
            });
            command_dispatch::reports::run_poly_two_leg_report(
                command_dispatch::reports::PolyTwoLegReportRequest {
                    input: path,
                    train_fraction,
                    ece_bins,
                    bootstrap_iterations,
                    output_json,
                    research_budget_bytes: config.storage.research_budget_bytes,
                },
            )?;
        }
        Command::CrossMarketFusionUpdate {
            config,
            path,
            dataset,
            window_id,
            window_start_ms,
            window_end_ms,
            finalized_at_ms,
            state_path,
            output_json,
        } => {
            let config = load_required_config(&config)?;
            let path =
                path.unwrap_or_else(|| PathBuf::from(&config.poly_two_leg_research.markouts_path));
            let governance = config.poly_two_leg_research.governance.clone();
            let state_path = state_path.unwrap_or_else(|| PathBuf::from(&governance.state_path));
            command_dispatch::fusion_update::run_cross_market_fusion_update(
                command_dispatch::fusion_update::CrossMarketFusionUpdateRequest {
                    input: path,
                    governance,
                    dataset,
                    window_id,
                    window_start_ms,
                    window_end_ms,
                    finalized_at_ms,
                    state_path,
                    output_json,
                    markov_model_path: PathBuf::from(
                        &config.poly_two_leg_research.markov_model_path,
                    ),
                    fusion_model_path: PathBuf::from(
                        &config.poly_two_leg_research.fusion_model_path,
                    ),
                },
            )?;
        }
        Command::TenMinuteCandidateUpdate {
            config,
            path,
            window_id,
            window_start_ms,
            window_end_ms,
            finalized_at_ms,
            state_path,
            output_json,
        } => {
            let config = load_required_config(&config)?;
            let input_protocol = config.ten_minute_pricing.candidate_input_protocol();
            let path =
                path.unwrap_or_else(|| PathBuf::from(&config.ten_minute_pricing.markouts_path));
            let state_path = state_path
                .unwrap_or_else(|| PathBuf::from(&config.ten_minute_candidate_mining.state_path));
            let output_json = output_json.unwrap_or_else(|| {
                render_research_output_path(
                    &config.ten_minute_candidate_mining.report_template,
                    Some(window_start_ms),
                    Some(window_end_ms),
                )
            });
            command_dispatch::reports::run_ten_minute_candidate_update(
                command_dispatch::reports::TenMinuteCandidateUpdateRequest {
                    input: path,
                    max_markout_lag_ms: config.ten_minute_pricing.max_markout_lag_ms,
                    mining_config: config.ten_minute_candidate_mining.clone(),
                    input_protocol,
                    window_id,
                    window_start_ms,
                    window_end_ms,
                    finalized_at_ms,
                    state_path,
                    output_json,
                    fair_model_path: PathBuf::from(
                        &config.ten_minute_candidate_mining.fair_model_path,
                    ),
                },
            )?;
        }
        _ => unreachable!("non-report command routed to research report dispatcher"),
    }
    Ok(())
}
