use super::*;

pub(super) fn dispatch(command: Command) -> anyhow::Result<()> {
    match command {
        Command::MicrostructureEdge {
            config,
            path,
            research_action,
            min_samples,
            cluster_gap_sec,
            top,
            recent_hours,
            window_hours,
            train_fraction,
            schedule_seed,
            slot_start_ms,
            random_offset_minutes,
            window_start_ms,
            window_end_ms,
            settlement_delay_sec,
            finalized_at_ms,
            include_low_quality,
            output_json,
        } => {
            let config = load_required_config(&config)?;
            let input = path
                .unwrap_or_else(|| PathBuf::from(&config.alert.microstructure_markouts_csv_path));
            let output_json = output_json.unwrap_or_else(|| {
                let template = if window_start_ms.is_some() {
                    &config.research_outputs.forward_edge_report_template
                } else {
                    &config.research_outputs.microstructure_edge_report_template
                };
                render_research_output_path(template, window_start_ms, window_end_ms)
            });
            command_dispatch::microstructure_reports::run_edge(
                command_dispatch::microstructure_reports::MicrostructureEdgeRequest {
                    input,
                    research_action,
                    min_samples,
                    cluster_gap_sec,
                    top,
                    recent_hours,
                    window_hours,
                    train_fraction,
                    schedule_seed,
                    slot_start_ms,
                    random_offset_minutes,
                    window_start_ms,
                    window_end_ms,
                    settlement_delay_sec,
                    finalized_at_ms,
                    include_low_quality,
                    max_markout_lag_ms: config.microstructure_samples.max_markout_lag_ms,
                    output_json,
                },
            )?;
        }
        Command::MicrostructureAsofReversal {
            config,
            path,
            horizons_sec,
            min_samples,
            min_baseline_samples,
            cluster_gap_sec,
            history_hours,
            window_start_ms,
            window_end_ms,
            max_markout_lag_ms,
            include_low_quality,
            output_json,
        } => {
            let config = load_required_config(&config)?;
            let input = path
                .unwrap_or_else(|| PathBuf::from(&config.alert.microstructure_markouts_csv_path));
            let output_json = output_json.unwrap_or_else(|| {
                let template = if window_start_ms.is_some() {
                    &config
                        .research_outputs
                        .forward_asof_reversal_report_template
                } else {
                    &config
                        .research_outputs
                        .microstructure_asof_reversal_report_template
                };
                render_research_output_path(template, window_start_ms, window_end_ms)
            });
            command_dispatch::microstructure_reports::run_asof_reversal(
                command_dispatch::microstructure_reports::AsOfReversalRequest {
                    input,
                    horizons_sec,
                    min_samples,
                    min_baseline_samples,
                    cluster_gap_sec,
                    history_hours,
                    window_start_ms,
                    window_end_ms,
                    max_markout_lag_ms,
                    include_low_quality,
                    output_json,
                },
            )?;
        }
        Command::MicrostructureFreezeUpdate {
            config,
            path,
            window_id,
            window_start_ms,
            window_end_ms,
            settlement_delay_sec,
            finalized_at_ms,
            cluster_gap_sec,
            include_low_quality,
            state_path,
            output_json,
        } => {
            let config = load_required_config(&config)?;
            let input = path
                .unwrap_or_else(|| PathBuf::from(&config.alert.microstructure_markouts_csv_path));
            let state_path = state_path
                .unwrap_or_else(|| PathBuf::from(&config.microstructure_freeze.state_path));
            let output_json = output_json.unwrap_or_else(|| {
                render_research_output_path(
                    &config.microstructure_freeze.report_template,
                    Some(window_start_ms),
                    Some(window_end_ms),
                )
            });
            command_dispatch::microstructure_reports::run_freeze_update(
                command_dispatch::microstructure_reports::MicrostructureFreezeRequest {
                    input,
                    window_id,
                    window_start_ms,
                    window_end_ms,
                    settlement_delay_sec,
                    finalized_at_ms,
                    cluster_gap_sec,
                    include_low_quality,
                    max_markout_lag_ms: config.microstructure_samples.max_markout_lag_ms,
                    state_path,
                    output_json,
                    policy: config.microstructure_freeze.clone(),
                },
            )?;
        }
        Command::AlphaContextEdge {
            config,
            path,
            cluster_gap_sec,
            min_samples,
            top,
            recent_hours,
            window_start_ms,
            window_end_ms,
            generation_id,
            finalized_at_ms,
            selected_only,
            execution_allowed_only,
            skip_empty_output,
            output_json,
        } => {
            let config = load_required_config(&config)?;
            let input = path
                .unwrap_or_else(|| PathBuf::from(&config.alert.alpha_context_markouts_csv_path));
            let output_json = output_json.unwrap_or_else(|| {
                render_research_output_path(
                    &config.research_outputs.alpha_context_edge_report_template,
                    None,
                    None,
                )
            });
            command_dispatch::microstructure_reports::run_alpha_context_edge(
                command_dispatch::microstructure_reports::AlphaContextEdgeRequest {
                    input,
                    cluster_gap_sec,
                    min_samples,
                    top,
                    recent_hours,
                    window_start_ms,
                    window_end_ms,
                    generation_id,
                    finalized_at_ms,
                    selected_only,
                    execution_allowed_only,
                    skip_empty_output,
                    max_markout_lag_ms: config.microstructure_samples.max_markout_lag_ms,
                    output_json,
                },
            )?;
        }
        _ => unreachable!("non-microstructure command routed to microstructure dispatcher"),
    }
    Ok(())
}
