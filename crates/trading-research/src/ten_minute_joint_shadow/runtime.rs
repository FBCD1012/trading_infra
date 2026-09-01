use std::{fs, path::Path};

use anyhow::{Context, ensure};
use trading_infra::process_lock::RecoverablePidLock;

use crate::{
    ten_minute_m2::{M2LiveState, load_m2_live_state},
    ten_minute_path_risk_v2::{
        PathRiskV2FutureOosStateV2, PathRiskV2Phase, load_path_risk_v2_raw_state,
    },
};

use super::{
    InputStatusV1, JointSettlementV1, JointShadowEventV1, JointShadowPolicyV1, JointShadowReportV1,
    JointShadowStateV1, attach_joint_settlement, build_joint_shadow_audit_summary,
    build_joint_shadow_report, initialize_joint_shadow_state, join_upstream_states,
    load_joint_shadow_state, persist_joint_shadow_artifacts, upsert_joint_evaluation,
};

pub const JOINT_SHADOW_LOCK_FILE: &str = "joint_shadow_state_v1.lock";
pub const JOINT_SHADOW_RUNTIME_LOCK_FILE: &str = "joint_shadow_runtime_v1.lock";

#[derive(Debug)]
pub struct JointShadowUpdateV1 {
    pub state: JointShadowStateV1,
    pub report: JointShadowReportV1,
    pub progress: JointShadowProgressV1,
    pub changed_windows: usize,
    pub added_settlements: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JointShadowProgressV1 {
    Updated,
    NoChange,
    UpstreamStale {
        m2_age_ms: i64,
        path_age_ms: i64,
        stale_after_ms: i64,
    },
}

pub fn render_joint_progress_line(progress: &JointShadowProgressV1) -> Option<String> {
    match progress {
        JointShadowProgressV1::UpstreamStale {
            m2_age_ms,
            path_age_ms,
            stale_after_ms,
        } => Some(format!(
            "[等待上游] M2/M3 age={:.1}s · PathRisk age={:.1}s · limit={:.1}s · 未新增窗口",
            *m2_age_ms as f64 / 1_000.0,
            *path_age_ms as f64 / 1_000.0,
            *stale_after_ms as f64 / 1_000.0,
        )),
        JointShadowProgressV1::Updated | JointShadowProgressV1::NoChange => None,
    }
}

pub fn render_joint_event_lines(event: &JointShadowEventV1) -> Vec<String> {
    let evaluation = &event.evaluation;
    let mut lines = Vec::new();
    if let Some(m2) = &evaluation.input.m2 {
        let path = evaluation
            .input
            .path_m2
            .as_ref()
            .map(|value| {
                format!(
                    "上P80 {:.1}bps / 下P80 {:.1}bps",
                    value.upper_bps[1], value.lower_bps[1]
                )
            })
            .unwrap_or_else(|| "路径缺失".into());
        lines.push(format!(
            "[联合 M2] {} | M2={} {:.1}% | {} | 结算线距离={:.1}bps | {:?}",
            window_label(
                evaluation.input.window_start_ms,
                evaluation.input.target_settlement_ms
            ),
            direction_label(m2.up_probability),
            directional_confidence(m2.up_probability) * 100.0,
            path,
            m2.signed_distance_to_strike_bps,
            evaluation.m2_survival,
        ));
    }
    if let Some(m3) = &evaluation.input.m3 {
        lines.push(format!(
            "[联合 M3] M3={} {:.1}% | 定价={:?} | 路径={:?} | 联合={:?}",
            direction_label(m3.up_probability),
            directional_confidence(m3.up_probability) * 100.0,
            evaluation.pricing_relation,
            evaluation.path_geometry,
            evaluation.interpretation,
        ));
    }
    if evaluation.status != InputStatusV1::Complete {
        lines.push(format!(
            "[联合状态] {:?} | 原因={}",
            evaluation.status,
            evaluation
                .reasons
                .iter()
                .map(|value| format!("{value:?}"))
                .collect::<Vec<_>>()
                .join("|")
        ));
    }
    if let Some(settlement) = &event.settlement {
        lines.push(format!(
            "[结算对比] 实际={:?} | M2={} | M3={} | 联合={:?} | M2实际路径=+{:.1}/-{:.1}bps | M3实际路径=+{:.1}/-{:.1}bps",
            settlement.outcome,
            hit_label(evaluation.input.m2.as_ref().map(|x| x.up_probability), settlement.outcome),
            hit_label(evaluation.input.m3.as_ref().map(|x| x.up_probability), settlement.outcome),
            evaluation.interpretation,
            settlement.m2_max_up_bps,
            settlement.m2_max_down_bps,
            settlement.m3_max_up_bps,
            settlement.m3_max_down_bps,
        ));
    }
    lines
}

pub fn render_joint_snapshot(
    state: &JointShadowStateV1,
    report: &JointShadowReportV1,
) -> anyhow::Result<String> {
    let audit = build_joint_shadow_audit_summary(state)?;
    let mut lines = state
        .events
        .last()
        .map(render_joint_event_lines)
        .unwrap_or_else(|| vec!["[联合状态] 等待首个十分钟窗口".into()]);
    lines.push(format!(
        "[累计] 审计窗口={} · 准入窗口={} · 有效完整={} · 已结算={} · 历史陈旧无效={} · 联合概率=未训练",
        audit.audit_windows,
        audit.admitted_windows,
        audit.complete_windows,
        report.settled_windows,
        audit.stale_invalid_windows,
    ));
    Ok(lines.join("\n"))
}

fn window_label(start: i64, target: i64) -> String {
    let format = |timestamp| {
        chrono::DateTime::from_timestamp_millis(timestamp)
            .map(|value| {
                value
                    .with_timezone(&chrono::Local)
                    .format("%H:%M")
                    .to_string()
            })
            .unwrap_or_else(|| timestamp.to_string())
    };
    format!("{}→{}", format(start), format(target))
}

fn direction_label(probability: f64) -> &'static str {
    if probability > 0.5 {
        "UP"
    } else if probability < 0.5 {
        "DOWN"
    } else {
        "FLAT"
    }
}

fn directional_confidence(probability: f64) -> f64 {
    probability.max(1.0 - probability)
}

fn hit_label(
    probability: Option<f64>,
    outcome: crate::ten_minute_m2::M2LiveOutcome,
) -> &'static str {
    use crate::ten_minute_m2::M2LiveOutcome;
    match (probability, outcome) {
        (_, M2LiveOutcome::Flat) | (None, _) => "N/A",
        (Some(value), M2LiveOutcome::Up) if value > 0.5 => "HIT",
        (Some(value), M2LiveOutcome::Down) if value < 0.5 => "HIT",
        _ => "MISS",
    }
}

pub fn update_joint_shadow_from_dirs(
    m2_dir: &Path,
    path_dir: &Path,
    output_dir: &Path,
    now_ms: i64,
    policy: &JointShadowPolicyV1,
) -> anyhow::Result<JointShadowUpdateV1> {
    policy.validate()?;
    let m2 = load_m2_live_state(m2_dir).context("failed to load canonical M2/M3 state")?;
    let path = load_path_risk_v2_raw_state(path_dir)
        .context("failed to load canonical raw-only Path Risk V2 state")?;
    let m2_age_ms = now_ms.saturating_sub(m2.updated_at_ms);
    let path_age_ms = now_ms.saturating_sub(path.updated_at_ms);
    if m2_age_ms > policy.source_state_stale_after_ms
        || path_age_ms > policy.source_state_stale_after_ms
    {
        let state_path = output_dir.join(super::JOINT_SHADOW_STATE_FILE);
        let state = if state_path.exists() {
            load_joint_shadow_state(output_dir)?
        } else {
            initialize_joint_shadow_state(
                &m2.identity_sha256,
                &path.identity_sha256,
                policy,
                now_ms,
            )?
        };
        let report = build_joint_shadow_report(&state)?;
        return Ok(JointShadowUpdateV1 {
            state,
            report,
            progress: JointShadowProgressV1::UpstreamStale {
                m2_age_ms,
                path_age_ms,
                stale_after_ms: policy.source_state_stale_after_ms,
            },
            changed_windows: 0,
            added_settlements: 0,
        });
    }
    fs::create_dir_all(output_dir)?;
    let _lock = RecoverablePidLock::acquire(
        &output_dir.join(JOINT_SHADOW_LOCK_FILE),
        "ten-minute joint shadow update already running",
    )?;
    let state_path = output_dir.join(super::JOINT_SHADOW_STATE_FILE);
    let existing = state_path
        .exists()
        .then(|| load_joint_shadow_state(output_dir))
        .transpose()?;
    let update = update_joint_shadow_from_states(&m2, &path, existing, now_ms, policy)?;
    // A successful no-change poll is still a liveness heartbeat.  Persist it
    // so downstream consumers can distinguish a healthy quiet upstream from
    // a stopped joint observer.  Stale upstream never advances this file.
    if !matches!(update.progress, JointShadowProgressV1::UpstreamStale { .. }) {
        persist_joint_shadow_artifacts(output_dir, &update.state, &update.report)?;
    }
    Ok(update)
}

pub fn update_joint_shadow_from_states(
    m2: &M2LiveState,
    path: &PathRiskV2FutureOosStateV2,
    existing: Option<JointShadowStateV1>,
    now_ms: i64,
    policy: &JointShadowPolicyV1,
) -> anyhow::Result<JointShadowUpdateV1> {
    policy.validate()?;
    let mut state = if let Some(state) = existing {
        ensure!(
            state.identity.m2_identity_sha256 == m2.identity_sha256
                && state.identity.path_identity_sha256 == path.identity_sha256
                && state.identity.policy == *policy,
            "joint shadow upstream identity or policy changed; use a new output directory"
        );
        state
    } else {
        initialize_joint_shadow_state(&m2.identity_sha256, &path.identity_sha256, policy, now_ms)?
    };
    ensure!(
        now_ms >= state.updated_at_ms,
        "joint shadow clock moved backwards"
    );

    let m2_age_ms = now_ms.saturating_sub(m2.updated_at_ms);
    let path_age_ms = now_ms.saturating_sub(path.updated_at_ms);
    if m2_age_ms > policy.source_state_stale_after_ms
        || path_age_ms > policy.source_state_stale_after_ms
    {
        let report = build_joint_shadow_report(&state)?;
        return Ok(JointShadowUpdateV1 {
            state,
            report,
            progress: JointShadowProgressV1::UpstreamStale {
                m2_age_ms,
                path_age_ms,
                stale_after_ms: policy.source_state_stale_after_ms,
            },
            changed_windows: 0,
            added_settlements: 0,
        });
    }

    let current_window = now_ms.div_euclid(600_000) * 600_000;
    let mut windows = state
        .events
        .iter()
        .filter(|event| event.settlement.is_none())
        .map(|event| event.evaluation.input.window_start_ms)
        .collect::<Vec<_>>();
    windows.push(current_window);
    windows.sort_unstable();
    windows.dedup();

    let mut changed_windows = 0;
    for window in windows {
        // Rolling upstream states are allowed to evict older phase inputs.
        // Rejoining a historical incomplete window after that eviction would
        // reinterpret its last causal Partial/Awaiting state as Unavailable
        // and falsely trigger the lifecycle-regression guard. Historical
        // observations are immutable; only the current window may advance.
        if window != current_window {
            continue;
        }
        let existing = state
            .events
            .iter()
            .find(|event| event.evaluation.input.window_start_ms == window);
        // A complete joint prediction is a frozen causal observation.  The
        // rolling upstream runtime may later evict that window before its
        // settlement is attached; do not reinterpret the frozen prediction
        // as partial/unavailable merely because it is no longer in memory.
        if existing.is_some_and(|event| event.evaluation.status == InputStatusV1::Complete) {
            continue;
        }
        let evaluation = join_upstream_states(&m2, &path, window, now_ms, policy);
        let already_exists = existing.is_some();
        if !already_exists && window != current_window {
            continue;
        }
        if upsert_joint_evaluation(&mut state, evaluation, now_ms)? {
            changed_windows += 1;
        }
    }

    let mut added_settlements = 0;
    let pending = state
        .events
        .iter()
        .filter(|event| {
            event.settlement.is_none() && event.evaluation.status == InputStatusV1::Complete
        })
        .map(|event| event.evaluation.input.window_start_ms)
        .collect::<Vec<_>>();
    for window in pending {
        if let Some(settlement) = joint_settlement(&m2, &path, window)?
            && attach_joint_settlement(&mut state, window, settlement, now_ms)?
        {
            added_settlements += 1;
        }
    }
    // The observations may be unchanged while the observer is healthy.  Keep
    // the durable state heartbeat current without manufacturing an event.
    state.updated_at_ms = now_ms;
    let report = build_joint_shadow_report(&state)?;
    let progress = if changed_windows > 0 || added_settlements > 0 {
        JointShadowProgressV1::Updated
    } else {
        JointShadowProgressV1::NoChange
    };
    Ok(JointShadowUpdateV1 {
        state,
        report,
        progress,
        changed_windows,
        added_settlements,
    })
}

fn joint_settlement(
    m2: &M2LiveState,
    path: &PathRiskV2FutureOosStateV2,
    window: i64,
) -> anyhow::Result<Option<JointSettlementV1>> {
    let Some(m2_event) = m2
        .events
        .iter()
        .find(|event| event.window_start_ms == window)
    else {
        return Ok(None);
    };
    let Some(m2_settlement) = &m2_event.settlement else {
        return Ok(None);
    };
    let path_event = |phase| {
        path.events.iter().find(|event| {
            event.prediction.window_start_ms == window && event.prediction.phase == phase
        })
    };
    let (Some(path_m2), Some(path_m3)) = (
        path_event(PathRiskV2Phase::M2),
        path_event(PathRiskV2Phase::M3),
    ) else {
        return Ok(None);
    };
    let (Some(settlement_m2), Some(settlement_m3)) = (&path_m2.settlement, &path_m3.settlement)
    else {
        return Ok(None);
    };
    ensure!(
        m2_event.target_settlement_ms == window + 600_000
            && path_m2.prediction.target_settlement_ms == m2_event.target_settlement_ms
            && path_m3.prediction.target_settlement_ms == m2_event.target_settlement_ms,
        "joint shadow settlement identity mismatch"
    );
    Ok(Some(JointSettlementV1 {
        target_settlement_ms: m2_event.target_settlement_ms,
        settlement_time_ms: m2_settlement
            .settlement_time_ms
            .max(settlement_m2.settlement_time_ms)
            .max(settlement_m3.settlement_time_ms),
        outcome: m2_settlement.outcome,
        m2_max_up_bps: settlement_m2.max_up_bps,
        m2_max_down_bps: settlement_m2.max_down_bps,
        m3_max_up_bps: settlement_m3.max_up_bps,
        m3_max_down_bps: settlement_m3.max_down_bps,
        actionable: false,
    }))
}
