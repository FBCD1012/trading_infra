use std::path::PathBuf;

use anyhow::Context;

use crate::{
    alpha_context, microstructure_asof_reversal, microstructure_edge, microstructure_freeze,
};

pub struct MicrostructureEdgeRequest {
    pub input: PathBuf,
    pub research_action: Option<String>,
    pub min_samples: usize,
    pub cluster_gap_sec: u64,
    pub top: usize,
    pub recent_hours: Option<u64>,
    pub window_hours: Option<u64>,
    pub train_fraction: Option<f64>,
    pub schedule_seed: Option<u64>,
    pub slot_start_ms: Option<i64>,
    pub random_offset_minutes: Option<u64>,
    pub window_start_ms: Option<i64>,
    pub window_end_ms: Option<i64>,
    pub settlement_delay_sec: u64,
    pub finalized_at_ms: Option<i64>,
    pub include_low_quality: bool,
    pub max_markout_lag_ms: i64,
    pub output_json: PathBuf,
}

pub struct MicrostructureFreezeRequest {
    pub input: PathBuf,
    pub window_id: String,
    pub window_start_ms: i64,
    pub window_end_ms: i64,
    pub settlement_delay_sec: u64,
    pub finalized_at_ms: i64,
    pub cluster_gap_sec: u64,
    pub include_low_quality: bool,
    pub max_markout_lag_ms: i64,
    pub state_path: PathBuf,
    pub output_json: PathBuf,
    pub policy: microstructure_freeze::MicrostructureFreezeConfig,
}

pub struct AsOfReversalRequest {
    pub input: PathBuf,
    pub horizons_sec: String,
    pub min_samples: usize,
    pub min_baseline_samples: usize,
    pub cluster_gap_sec: u64,
    pub history_hours: u64,
    pub window_start_ms: Option<i64>,
    pub window_end_ms: Option<i64>,
    pub max_markout_lag_ms: i64,
    pub include_low_quality: bool,
    pub output_json: PathBuf,
}

pub struct AlphaContextEdgeRequest {
    pub input: PathBuf,
    pub cluster_gap_sec: u64,
    pub min_samples: usize,
    pub top: usize,
    pub recent_hours: Option<u64>,
    pub window_start_ms: Option<i64>,
    pub window_end_ms: Option<i64>,
    pub generation_id: Option<String>,
    pub finalized_at_ms: Option<i64>,
    pub selected_only: bool,
    pub execution_allowed_only: bool,
    pub skip_empty_output: bool,
    pub max_markout_lag_ms: i64,
    pub output_json: PathBuf,
}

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

pub fn run_edge(request: MicrostructureEdgeRequest) -> anyhow::Result<()> {
    let (mut records, window_coverage) = match (request.window_start_ms, request.window_end_ms) {
        (Some(start_ms), Some(end_ms)) => {
            let loaded = microstructure_edge::load_microstructure_markout_window(
                &request.input,
                start_ms,
                end_ms,
            )?;
            (loaded.records, Some(loaded.coverage))
        }
        _ => (
            microstructure_edge::load_microstructure_markouts_csv(&request.input)?,
            None,
        ),
    };
    if let Some(recent_hours) = request.recent_hours {
        records = microstructure_edge::filter_recent_records(&records, recent_hours);
    }
    if let Some(research_action) = request.research_action {
        records.retain(|record| record.research_action == research_action);
    }
    let edge_config = microstructure_edge::EdgeBaselineConfig {
        min_samples: request.min_samples,
        cluster_gap_sec: request.cluster_gap_sec,
        high_confidence_only: !request.include_low_quality,
        execution_grade_only: !request.include_low_quality,
        max_markout_lag_ms: request.max_markout_lag_ms,
    };
    let forward_values = (
        request.schedule_seed,
        request.slot_start_ms,
        request.random_offset_minutes,
        request.window_start_ms,
        request.window_end_ms,
        request.finalized_at_ms,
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
                request.recent_hours.is_none() && request.window_hours.is_none(),
                "forward window options cannot be combined with historical window options"
            );
            Some(microstructure_edge::ForwardWindowSpec {
                schedule_seed,
                slot_start_ms,
                random_offset_minutes,
                window_start_ms,
                window_end_ms,
                settlement_delay_sec: request.settlement_delay_sec,
                finalized_at_ms,
            })
        }
        (None, None, None, None, None, None) => None,
        _ => anyhow::bail!(
            "forward window requires schedule-seed, slot-start-ms, random-offset-minutes, window-start-ms, window-end-ms, and finalized-at-ms"
        ),
    };
    anyhow::ensure!(
        request.train_fraction.is_none()
            || (forward_spec.is_none() && request.window_hours.is_none()),
        "train-fraction cannot be combined with forward or fixed-window options"
    );
    let output_payload = if let Some(train_fraction) = request.train_fraction {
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
            microstructure_edge::format_edge_baseline_report(&report.train, request.top),
            microstructure_edge::format_edge_baseline_report(&report.evaluation, request.top)
        );
        serde_json::to_string_pretty(&report)?
    } else if let Some(spec) = forward_spec {
        let mut report =
            microstructure_edge::build_forward_window_edge_report(&records, edge_config, spec)?;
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
            microstructure_edge::format_edge_baseline_report(&report.report, request.top)
        );
        serde_json::to_string_pretty(&report)?
    } else if let Some(window_hours) = request.window_hours {
        let reports = microstructure_edge::build_windowed_edge_baseline_reports(
            &records,
            edge_config,
            window_hours,
        );
        println!(
            "{}",
            microstructure_edge::format_windowed_edge_baseline_reports(&reports, request.top)
        );
        serde_json::to_string_pretty(&reports)?
    } else {
        let report = microstructure_edge::build_edge_baseline_report(&records, edge_config);
        println!(
            "{}",
            microstructure_edge::format_edge_baseline_report(&report, request.top)
        );
        serde_json::to_string_pretty(&report)?
    };
    trading_infra::storage::atomic_file::write_text(
        &request.output_json,
        &output_payload,
        trading_infra::storage::atomic_file::WritePolicy::Replace,
        trading_infra::storage::atomic_file::Durability::Buffered,
    )
    .with_context(|| format!("failed to write {}", request.output_json.display()))?;
    eprintln!("edge 报表 JSON 已写入 {}", request.output_json.display());
    Ok(())
}

pub fn run_freeze_update(request: MicrostructureFreezeRequest) -> anyhow::Result<()> {
    anyhow::ensure!(
        request.policy.enabled,
        "microstructure freeze pipeline is disabled"
    );
    anyhow::ensure!(
        !request.policy.auto_register_paper && !request.policy.auto_register_live,
        "automatic Paper or Live registration is forbidden"
    );
    anyhow::ensure!(
        request.window_end_ms > request.window_start_ms,
        "freeze window end must be after start"
    );
    let settlement_delay_ms = i64::try_from(request.settlement_delay_sec)
        .context("settlement delay exceeds i64")?
        .saturating_mul(1_000);
    anyhow::ensure!(
        request.finalized_at_ms >= request.window_end_ms.saturating_add(settlement_delay_ms),
        "freeze window cannot finalize before all 600s markouts are due"
    );
    let loaded = microstructure_edge::load_microstructure_markout_window(
        &request.input,
        request.window_start_ms,
        request.window_end_ms,
    )?;
    loaded.ensure_complete()?;
    let edge_config = microstructure_edge::EdgeBaselineConfig {
        min_samples: 1,
        cluster_gap_sec: request.cluster_gap_sec,
        high_confidence_only: !request.include_low_quality,
        execution_grade_only: !request.include_low_quality,
        max_markout_lag_ms: request.max_markout_lag_ms,
    };
    let metrics = microstructure_edge::build_freeze_window_metrics(
        &loaded.records,
        edge_config,
        request.window_start_ms,
        request.window_end_ms,
    );
    let window = microstructure_freeze::FreezeWindowUpdate {
        window_id: request.window_id,
        window_start_ms: request.window_start_ms,
        window_end_ms: request.window_end_ms,
        finalized_at_ms: request.finalized_at_ms,
        metrics,
    };
    let _state_lock = microstructure_freeze::acquire_freeze_state_lock(&request.state_path)?;
    let mut state = microstructure_freeze::load_freeze_state(&request.state_path)?;
    let update = microstructure_freeze::apply_freeze_window(&mut state, &request.policy, &window)?;
    microstructure_freeze::persist_freeze_state_atomic(&request.state_path, &state)?;
    let report = microstructure_freeze::FrozenValidationReport {
        schema_version: microstructure_freeze::FREEZE_STATE_SCHEMA_VERSION.to_string(),
        generated_at_ms: request.finalized_at_ms,
        window,
        update: update.clone(),
        state: microstructure_freeze::FrozenValidationStateSummary::from_state(&state),
    };
    microstructure_freeze::persist_frozen_validation_report_atomic(&request.output_json, &report)?;
    println!(
        "[冻结] window={} | duplicate={} | new={} | candidates={} | state={} | report={}",
        update.window_id,
        update.duplicate_window,
        update.newly_frozen.len(),
        update.candidate_count,
        request.state_path.display(),
        request.output_json.display()
    );
    Ok(())
}

pub fn run_asof_reversal(request: AsOfReversalRequest) -> anyhow::Result<()> {
    anyhow::ensure!(
        request.window_start_ms.is_some() == request.window_end_ms.is_some(),
        "as-of reversal window requires both window-start-ms and window-end-ms"
    );
    let records = if let (Some(start_ms), Some(end_ms)) =
        (request.window_start_ms, request.window_end_ms)
    {
        let history_start_ms = start_ms.saturating_sub(request.history_hours as i64 * 3_600_000);
        microstructure_edge::load_microstructure_markout_window(
            &request.input,
            history_start_ms,
            end_ms,
        )?
        .records
    } else {
        microstructure_edge::load_microstructure_markouts_csv(&request.input)?
    };
    let report = microstructure_asof_reversal::build_asof_reversal_report(
        &records,
        microstructure_asof_reversal::AsOfReversalConfig {
            horizons_sec: parse_horizons(&request.horizons_sec)?,
            min_samples: request.min_samples,
            min_baseline_samples: request.min_baseline_samples,
            cluster_gap_sec: request.cluster_gap_sec,
            high_confidence_only: !request.include_low_quality,
            execution_grade_only: !request.include_low_quality,
            max_markout_lag_ms: request.max_markout_lag_ms,
            candidate_window_ms: request.window_start_ms.zip(request.window_end_ms),
        },
    );
    println!(
        "as-of 反转报告 | 输入={} | 历史有效={} | 当前窗口={} | 组合={}",
        report.input_rows,
        report.eligible_rows,
        report.clustered_rows,
        report.groups.len()
    );
    trading_infra::storage::atomic_json::write_pretty(&request.output_json, &report)
        .with_context(|| format!("failed to write {}", request.output_json.display()))?;
    eprintln!(
        "as-of 反转报告 JSON 已写入 {}",
        request.output_json.display()
    );
    Ok(())
}

pub fn run_alpha_context_edge(request: AlphaContextEdgeRequest) -> anyhow::Result<()> {
    let mut records = alpha_context::load_alpha_context_markouts_csv(&request.input)?;
    anyhow::ensure!(
        request.recent_hours.is_none()
            || (request.window_start_ms.is_none() && request.window_end_ms.is_none()),
        "--recent-hours cannot be combined with an exact Alpha window"
    );
    if let Some(recent_hours) = request.recent_hours {
        records = alpha_context::filter_recent_alpha_context_records(&records, recent_hours);
    }
    let window = match (request.window_start_ms, request.window_end_ms) {
        (Some(window_start_ms), Some(window_end_ms)) => {
            let generation_id = request
                .generation_id
                .filter(|value| !value.trim().is_empty())
                .context("--generation-id is required for an exact Alpha window")?;
            let finalized_at_ms = request
                .finalized_at_ms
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
                request.generation_id.is_none() && request.finalized_at_ms.is_none(),
                "Alpha window provenance requires --window-start-ms and --window-end-ms"
            );
            None
        }
        _ => anyhow::bail!("--window-start-ms and --window-end-ms must be provided together"),
    };
    let mut report = alpha_context::build_alpha_context_edge_report(
        &records,
        alpha_context::AlphaContextEdgeConfig {
            min_samples: request.min_samples,
            selected_only: request.selected_only,
            execution_allowed_only: request.execution_allowed_only,
            cluster_gap_sec: request.cluster_gap_sec,
            max_markout_lag_ms: request.max_markout_lag_ms,
        },
    );
    report.window = window;
    println!(
        "{}",
        alpha_context::format_alpha_context_edge_report(&report, request.top)
    );
    if !alpha_context::alpha_context_edge_output_required(&report, request.skip_empty_output) {
        eprintln!(
            "Alpha上下文窗口无合格 Edge；未写入 Edge JSON | input={} evaluated={}",
            report.input_rows, report.evaluated_rows
        );
    } else {
        trading_infra::storage::atomic_json::write_pretty(&request.output_json, &report)
            .with_context(|| format!("failed to write {}", request.output_json.display()))?;
        eprintln!(
            "Alpha上下文 Edge JSON 已写入 {}",
            request.output_json.display()
        );
    }
    Ok(())
}
