use super::*;

fn parse_horizons(raw: &str) -> anyhow::Result<Vec<u64>> {
    let horizons = raw
        .split(',')
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(|value| {
            value
                .parse::<u64>()
                .with_context(|| format!("invalid horizon `{value}`"))
        })
        .collect::<anyhow::Result<Vec<_>>>()?;
    anyhow::ensure!(!horizons.is_empty(), "at least one horizon is required");
    Ok(horizons)
}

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
            let path = path
                .unwrap_or_else(|| PathBuf::from(&config.alert.microstructure_markouts_csv_path));
            let (mut records, window_coverage) = match (window_start_ms, window_end_ms) {
                (Some(start_ms), Some(end_ms)) => {
                    let loaded = microstructure_edge::load_microstructure_markout_window(
                        &path, start_ms, end_ms,
                    )?;
                    (loaded.records, Some(loaded.coverage))
                }
                _ => (
                    microstructure_edge::load_microstructure_markouts_csv(&path)?,
                    None,
                ),
            };
            if let Some(recent_hours) = recent_hours {
                records = microstructure_edge::filter_recent_records(&records, recent_hours);
            }
            if let Some(research_action) = research_action {
                records.retain(|record| record.research_action == research_action);
            }
            let edge_config = microstructure_edge::EdgeBaselineConfig {
                min_samples,
                cluster_gap_sec,
                high_confidence_only: !include_low_quality,
                execution_grade_only: !include_low_quality,
                max_markout_lag_ms: config.microstructure_samples.max_markout_lag_ms,
            };
            let forward_values = (
                schedule_seed,
                slot_start_ms,
                random_offset_minutes,
                window_start_ms,
                window_end_ms,
                finalized_at_ms,
            );
            let forward_spec = match forward_values {
                (
                    Some(schedule_seed),
                    Some(slot_start_ms),
                    Some(random_offset_minutes),
                    Some(window_start_ms),
                    Some(window_end_ms),
                    Some(finalized_at_ms),
                ) => {
                    anyhow::ensure!(
                        recent_hours.is_none() && window_hours.is_none(),
                        "forward window options cannot be combined with historical window options"
                    );
                    Some(microstructure_edge::ForwardWindowSpec {
                        schedule_seed,
                        slot_start_ms,
                        random_offset_minutes,
                        window_start_ms,
                        window_end_ms,
                        settlement_delay_sec,
                        finalized_at_ms,
                    })
                }
                (None, None, None, None, None, None) => None,
                _ => anyhow::bail!(
                    "forward window requires schedule-seed, slot-start-ms, random-offset-minutes, window-start-ms, window-end-ms, and finalized-at-ms"
                ),
            };
            anyhow::ensure!(
                train_fraction.is_none() || (forward_spec.is_none() && window_hours.is_none()),
                "train-fraction cannot be combined with forward or fixed-window options"
            );
            let output_payload = if let Some(train_fraction) = train_fraction {
                let report = microstructure_edge::build_out_of_sample_edge_report(
                    &records,
                    edge_config,
                    train_fraction,
                )?;
                println!(
                    "时间顺序样本外验证 | train={:.1}% | train_groups={} | train_eval={} | oos_eval={}",
                    train_fraction * 100.0,
                    report.selected_train_groups,
                    report.train.evaluated_rows,
                    report.evaluation.evaluated_rows
                );
                println!(
                    "训练段:\n{}验证段:\n{}",
                    microstructure_edge::format_edge_baseline_report(&report.train, top),
                    microstructure_edge::format_edge_baseline_report(&report.evaluation, top)
                );
                serde_json::to_string_pretty(&report)?
            } else if let Some(spec) = forward_spec {
                let mut report = microstructure_edge::build_forward_window_edge_report(
                    &records,
                    edge_config,
                    spec,
                )?;
                report.coverage = window_coverage;
                println!(
                    "实时随机窗口 | slot={} | offset={}m | window={} -> {} | settle={}s",
                    report.schedule.slot_start,
                    report.schedule.random_offset_minutes,
                    report.schedule.window_start,
                    report.schedule.window_end,
                    report.schedule.settlement_delay_sec
                );
                println!(
                    "{}",
                    microstructure_edge::format_edge_baseline_report(&report.report, top)
                );
                serde_json::to_string_pretty(&report)?
            } else if let Some(window_hours) = window_hours {
                let reports = microstructure_edge::build_windowed_edge_baseline_reports(
                    &records,
                    edge_config,
                    window_hours,
                );
                println!(
                    "{}",
                    microstructure_edge::format_windowed_edge_baseline_reports(&reports, top)
                );
                serde_json::to_string_pretty(&reports)?
            } else {
                let report = microstructure_edge::build_edge_baseline_report(&records, edge_config);
                println!(
                    "{}",
                    microstructure_edge::format_edge_baseline_report(&report, top)
                );
                serde_json::to_string_pretty(&report)?
            };
            let output_json = output_json.unwrap_or_else(|| {
                let template = if window_start_ms.is_some() {
                    &config.research_outputs.forward_edge_report_template
                } else {
                    &config.research_outputs.microstructure_edge_report_template
                };
                render_research_output_path(template, window_start_ms, window_end_ms)
            });
            if let Some(parent) = output_json.parent() {
                if !parent.as_os_str().is_empty() {
                    std::fs::create_dir_all(parent).with_context(|| {
                        format!("failed to create output dir {}", parent.display())
                    })?;
                }
            }
            std::fs::write(&output_json, output_payload)
                .with_context(|| format!("failed to write {}", output_json.display()))?;
            eprintln!("edge 报表 JSON 已写入 {}", output_json.display());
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
            anyhow::ensure!(
                window_start_ms.is_some() == window_end_ms.is_some(),
                "as-of reversal window requires both window-start-ms and window-end-ms"
            );
            let path = path
                .unwrap_or_else(|| PathBuf::from(&config.alert.microstructure_markouts_csv_path));
            let records = if let (Some(start_ms), Some(end_ms)) = (window_start_ms, window_end_ms) {
                let history_start_ms = start_ms.saturating_sub(history_hours as i64 * 3_600_000);
                microstructure_edge::load_microstructure_markout_window(
                    &path,
                    history_start_ms,
                    end_ms,
                )?
                .records
            } else {
                microstructure_edge::load_microstructure_markouts_csv(&path)?
            };
            let report = microstructure_asof_reversal::build_asof_reversal_report(
                &records,
                microstructure_asof_reversal::AsOfReversalConfig {
                    horizons_sec: parse_horizons(&horizons_sec)?,
                    min_samples,
                    min_baseline_samples,
                    cluster_gap_sec,
                    high_confidence_only: !include_low_quality,
                    execution_grade_only: !include_low_quality,
                    max_markout_lag_ms,
                    candidate_window_ms: window_start_ms.zip(window_end_ms),
                },
            );
            println!(
                "as-of 反转报告 | 输入={} | 历史有效={} | 当前窗口={} | 组合={}",
                report.input_rows,
                report.eligible_rows,
                report.clustered_rows,
                report.groups.len()
            );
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
            if let Some(parent) = output_json.parent() {
                if !parent.as_os_str().is_empty() {
                    std::fs::create_dir_all(parent).with_context(|| {
                        format!("failed to create output dir {}", parent.display())
                    })?;
                }
            }
            std::fs::write(&output_json, serde_json::to_string_pretty(&report)?)
                .with_context(|| format!("failed to write {}", output_json.display()))?;
            eprintln!("as-of 反转报告 JSON 已写入 {}", output_json.display());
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
            anyhow::ensure!(
                config.microstructure_freeze.enabled,
                "microstructure freeze pipeline is disabled"
            );
            anyhow::ensure!(
                !config.microstructure_freeze.auto_register_paper
                    && !config.microstructure_freeze.auto_register_live,
                "automatic Paper or Live registration is forbidden"
            );
            anyhow::ensure!(
                window_end_ms > window_start_ms,
                "freeze window end must be after start"
            );
            let settlement_delay_ms = i64::try_from(settlement_delay_sec)
                .context("settlement delay exceeds i64")?
                .saturating_mul(1_000);
            anyhow::ensure!(
                finalized_at_ms >= window_end_ms.saturating_add(settlement_delay_ms),
                "freeze window cannot finalize before all 600s markouts are due"
            );

            let path = path
                .unwrap_or_else(|| PathBuf::from(&config.alert.microstructure_markouts_csv_path));
            let loaded = microstructure_edge::load_microstructure_markout_window(
                &path,
                window_start_ms,
                window_end_ms,
            )?;
            loaded.ensure_complete()?;
            let edge_config = microstructure_edge::EdgeBaselineConfig {
                min_samples: 1,
                cluster_gap_sec,
                high_confidence_only: !include_low_quality,
                execution_grade_only: !include_low_quality,
                max_markout_lag_ms: config.microstructure_samples.max_markout_lag_ms,
            };
            let metrics = microstructure_edge::build_freeze_window_metrics(
                &loaded.records,
                edge_config,
                window_start_ms,
                window_end_ms,
            );
            let window = microstructure_freeze::FreezeWindowUpdate {
                window_id,
                window_start_ms,
                window_end_ms,
                finalized_at_ms,
                metrics,
            };
            let state_path = state_path
                .unwrap_or_else(|| PathBuf::from(&config.microstructure_freeze.state_path));
            let _state_lock = microstructure_freeze::acquire_freeze_state_lock(&state_path)?;
            let mut state = microstructure_freeze::load_freeze_state(&state_path)?;
            let update = microstructure_freeze::apply_freeze_window(
                &mut state,
                &config.microstructure_freeze,
                &window,
            )?;
            microstructure_freeze::persist_freeze_state_atomic(&state_path, &state)?;

            let output_json = output_json.unwrap_or_else(|| {
                render_research_output_path(
                    &config.microstructure_freeze.report_template,
                    Some(window_start_ms),
                    Some(window_end_ms),
                )
            });
            let report = microstructure_freeze::FrozenValidationReport {
                schema_version: microstructure_freeze::FREEZE_STATE_SCHEMA_VERSION.to_string(),
                generated_at_ms: finalized_at_ms,
                window,
                update: update.clone(),
                state: microstructure_freeze::FrozenValidationStateSummary::from_state(&state),
            };
            microstructure_freeze::persist_frozen_validation_report_atomic(&output_json, &report)?;
            println!(
                "[冻结] window={} | duplicate={} | new={} | candidates={} | state={} | report={}",
                update.window_id,
                update.duplicate_window,
                update.newly_frozen.len(),
                update.candidate_count,
                state_path.display(),
                output_json.display()
            );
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
            let path = path
                .unwrap_or_else(|| PathBuf::from(&config.alert.alpha_context_markouts_csv_path));
            let mut records = alpha_context::load_alpha_context_markouts_csv(&path)?;
            anyhow::ensure!(
                recent_hours.is_none() || (window_start_ms.is_none() && window_end_ms.is_none()),
                "--recent-hours cannot be combined with an exact Alpha window"
            );
            if let Some(recent_hours) = recent_hours {
                records =
                    alpha_context::filter_recent_alpha_context_records(&records, recent_hours);
            }
            let window = match (window_start_ms, window_end_ms) {
                (Some(window_start_ms), Some(window_end_ms)) => {
                    let generation_id = generation_id
                        .filter(|value| !value.trim().is_empty())
                        .context("--generation-id is required for an exact Alpha window")?;
                    let finalized_at_ms = finalized_at_ms
                        .context("--finalized-at-ms is required for an exact Alpha window")?;
                    anyhow::ensure!(
                        finalized_at_ms >= window_end_ms,
                        "Alpha window cannot be finalized before its end"
                    );
                    records = alpha_context::filter_alpha_context_records_by_window(
                        &records,
                        window_start_ms,
                        window_end_ms,
                    )?;
                    Some(alpha_context::AlphaContextWindowFinalization {
                        generation_id,
                        window_start_ms,
                        window_end_ms,
                        finalized_at_ms,
                    })
                }
                (None, None) => {
                    anyhow::ensure!(
                        generation_id.is_none() && finalized_at_ms.is_none(),
                        "Alpha window provenance requires --window-start-ms and --window-end-ms"
                    );
                    None
                }
                _ => {
                    anyhow::bail!("--window-start-ms and --window-end-ms must be provided together")
                }
            };
            let mut report = alpha_context::build_alpha_context_edge_report(
                &records,
                alpha_context::AlphaContextEdgeConfig {
                    min_samples,
                    selected_only,
                    execution_allowed_only,
                    cluster_gap_sec,
                    max_markout_lag_ms: config.microstructure_samples.max_markout_lag_ms,
                },
            );
            report.window = window;
            println!(
                "{}",
                alpha_context::format_alpha_context_edge_report(&report, top)
            );
            if !alpha_context::alpha_context_edge_output_required(&report, skip_empty_output) {
                eprintln!(
                    "Alpha上下文窗口无合格 Edge；未写入 Edge JSON | input={} evaluated={}",
                    report.input_rows, report.evaluated_rows
                );
            } else {
                let output_json = output_json.unwrap_or_else(|| {
                    render_research_output_path(
                        &config.research_outputs.alpha_context_edge_report_template,
                        None,
                        None,
                    )
                });
                if let Some(parent) = output_json.parent() {
                    if !parent.as_os_str().is_empty() {
                        std::fs::create_dir_all(parent).with_context(|| {
                            format!("failed to create output dir {}", parent.display())
                        })?;
                    }
                }
                std::fs::write(&output_json, serde_json::to_vec_pretty(&report)?)
                    .with_context(|| format!("failed to write {}", output_json.display()))?;
                eprintln!("Alpha上下文 Edge JSON 已写入 {}", output_json.display());
            }
        }

        _ => unreachable!("non-microstructure command routed to microstructure dispatcher"),
    }
    Ok(())
}
