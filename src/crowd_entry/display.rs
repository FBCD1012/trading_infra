use std::{collections::BTreeSet, path::Path};

use chrono::{Local, TimeZone};

use crate::{
    crowd_entry::{
        advice::{AdviceAction, EventContractDirection, StructuralAdviceV1},
        calibration::{FinalProbabilityEstimateV1, ProbabilityCalibrationStatusV1},
        contract::{ContractCandidate, RegisteredContract},
        failure_analysis::{
            FailurePatternIdV1, FailurePatternReportV1, FailurePatternStatusV1,
            ProbabilityAnalysisSampleV1, matched_patterns,
        },
        features::ZoneFeaturesV1,
        forecast::{ForecastDirection, ForecastDraft, ZoneSource},
        monte_carlo::MonteCarloEstimateV1,
        path_display_state::CrowdPathDisplayEvent,
        path_monte_carlo::{CrowdPathAdvice, CrowdPathEstimateV1, select_path_advice},
        runtime_probability::JointPathFrozenSignalV1,
        settlement::{
            CrowdEntryContractSettlementResult, CrowdEntryJointPathSettlementResultV1,
            CrowdEntryMonteCarloSettlementPayload, CrowdEntryMonteCarloSettlementResult,
        },
        trade_reservoir::TradeReservoirDiagnosticsV1,
    },
    liquidity::domain::types::DepthPressure,
};

pub struct CrowdEntryDisplayData<'a> {
    pub draft: &'a ForecastDraft,
    pub features: &'a ZoneFeaturesV1,
    pub advice: Option<&'a StructuralAdviceV1>,
    pub observed_at_ms: i64,
}

pub fn format_ready_line(symbol: &str, output_dir: &Path) -> String {
    format!(
        "[就绪] Crowd Entry · {symbol} · 十分钟研究 · 输出 {}",
        output_dir.display()
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MonteCarloWarmupDisplayV1 {
    pub trade_count: usize,
    pub required_trade_count: usize,
    pub residual_count: usize,
    pub required_residual_count: usize,
    pub aggressive_buy_count: usize,
    pub aggressive_sell_count: usize,
    pub history_span_ms: i64,
    pub execution_grade: bool,
}

pub fn format_monte_carlo_warmup_line(progress: &MonteCarloWarmupDisplayV1) -> String {
    format!(
        "[预热] 成交 {}/{} · 残差 {}/{} · 主动买 {} · 主动卖 {} · 历史 {:.1}s · {}",
        progress.trade_count,
        progress.required_trade_count,
        progress.residual_count,
        progress.required_residual_count,
        progress.aggressive_buy_count,
        progress.aggressive_sell_count,
        progress.history_span_ms as f64 / 1_000.0,
        if progress.execution_grade {
            "盘口完整"
        } else {
            "盘口不完整"
        },
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MonteCarloHeartbeatStatusV1 {
    WarmingUp,
    Observing,
    FrozenAwaitingSettlement,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MonteCarloHeartbeatDisplayV1 {
    pub p_up: Option<f64>,
    pub p_down: Option<f64>,
    pub status: MonteCarloHeartbeatStatusV1,
}

pub fn format_monte_carlo_heartbeat_line(progress: &MonteCarloHeartbeatDisplayV1) -> String {
    let status = match progress.status {
        MonteCarloHeartbeatStatusV1::WarmingUp => "数据预热中",
        MonteCarloHeartbeatStatusV1::Observing => "观察中",
        MonteCarloHeartbeatStatusV1::FrozenAwaitingSettlement => "冻结待结算",
    };
    match (progress.p_up, progress.p_down) {
        (Some(p_up), Some(p_down)) => format!(
            "[保活] MC UP {:.1}% / DOWN {:.1}% · 状态={status}",
            p_up * 100.0,
            p_down * 100.0,
        ),
        _ => format!("[保活] MC 未就绪 · 状态={status}"),
    }
}

pub fn format_final_probability_heartbeat_line(
    estimate: Option<&FinalProbabilityEstimateV1>,
    lifecycle_status: MonteCarloHeartbeatStatusV1,
) -> String {
    let phase = match lifecycle_status {
        MonteCarloHeartbeatStatusV1::WarmingUp => "数据预热中",
        MonteCarloHeartbeatStatusV1::Observing => "观察中",
        MonteCarloHeartbeatStatusV1::FrozenAwaitingSettlement => "冻结待结算",
    };
    let Some(estimate) = estimate else {
        return format!("[保活] 十分钟结算概率不可用 · 状态={phase}");
    };
    let probability_status = match estimate.status {
        ProbabilityCalibrationStatusV1::Structural => "结构概率·尚未经验校准",
        ProbabilityCalibrationStatusV1::EmpiricallyCalibrated => "经验校准概率",
    };
    format!(
        "[保活] 十分钟结算概率 UP {:.1}% / DOWN {:.1}% · 状态={probability_status} · 有效结算{} · 阶段={phase}",
        estimate.final_up * 100.0,
        estimate.final_down * 100.0,
        estimate.eligible_settlement_count,
    )
}

pub fn format_restored_freeze_card(
    symbol: &str,
    payload: &CrowdEntryMonteCarloSettlementPayload,
    now_ms: i64,
) -> Option<String> {
    if now_ms >= payload.target_ts_ms {
        return None;
    }
    let (probabilities, probability_status, eligible_settlements) =
        match payload.final_probability.as_ref() {
            Some(probability) => {
                let status = match probability.status {
                    ProbabilityCalibrationStatusV1::Structural => "结构概率 · 尚未经验校准",
                    ProbabilityCalibrationStatusV1::EmpiricallyCalibrated => "经验校准概率",
                };
                let samples = match probability.status {
                    ProbabilityCalibrationStatusV1::Structural => {
                        format!("{} · 当前不足以校准", probability.eligible_settlement_count)
                    }
                    ProbabilityCalibrationStatusV1::EmpiricallyCalibrated => {
                        format!("{} · 已用于经验校准", probability.eligible_settlement_count)
                    }
                };
                (
                    Some((probability.final_up, probability.final_down)),
                    status,
                    samples,
                )
            }
            None => (
                payload.monte_carlo.p_up.zip(payload.monte_carlo.p_down),
                "研究概率 · 未校准",
                "不可用 · 历史任务未保存校准计数".to_owned(),
            ),
        };
    let (frozen_probability, primary_direction) = probabilities.map_or_else(
        || ("不可用".to_owned(), "不可用".to_owned()),
        |(up, down)| {
            let frozen = format!("UP {:.1}% / DOWN {:.1}%", up * 100.0, down * 100.0);
            let primary = if up > down {
                format!("UP {:.1}%", up * 100.0)
            } else if down > up {
                format!("DOWN {:.1}%", down * 100.0)
            } else {
                "无明确方向 · UP/DOWN 各50.0%".to_owned()
            };
            (frozen, primary)
        },
    );
    let remaining_ms = payload.target_ts_ms.saturating_sub(now_ms);
    let remaining_secs = remaining_ms.saturating_add(999).div_euclid(1_000);
    Some(
        [
            format!(
                "┌─ [恢复冻结] {symbol} · {} ─────────",
                contract_window_label(payload.window_start_ms, payload.target_ts_ms)
            ),
            format!("│ 冻结预测       {frozen_probability}"),
            format!("│ 当前主方向     {primary_direction}"),
            format!("│ 概率状态       {probability_status}"),
            format!("│ 有效结算       {eligible_settlements}"),
            format!("│ 触发价格       {}", finite_price(payload.signal_price)),
            format!(
                "│ 固定结算       {} · 剩余{remaining_secs}秒",
                local_time(payload.target_ts_ms)
            ),
            "│ 恢复原因       程序重启 · 延续原冻结信号 · 不重新计算".to_owned(),
            "└──────────────────────────────────────────".to_owned(),
        ]
        .join("\n"),
    )
}

pub fn format_failure_review(
    sample: &ProbabilityAnalysisSampleV1,
    report: &FailurePatternReportV1,
) -> Option<String> {
    if sample.failed() != Some(true) {
        return None;
    }
    let predicted = if sample.final_p_up > 0.5 {
        "UP"
    } else {
        "DOWN"
    };
    let actual = if sample.event_up? { "UP" } else { "DOWN" };
    let mut lines = vec![format!(
        "[失败复盘] 预测 {predicted} {:.1}% · 实际 {actual}",
        sample.final_p_up.max(1.0 - sample.final_p_up) * 100.0
    )];
    let matched = matched_patterns(sample);
    if matched.is_empty() {
        lines.push("匹配规律：暂无预定义规律".to_owned());
        return Some(lines.join("\n"));
    }
    for pattern_id in matched.into_iter().take(3) {
        let Some(stats) = report
            .patterns
            .iter()
            .find(|stats| stats.pattern_id == pattern_id)
        else {
            continue;
        };
        lines.push(format!(
            "匹配规律：{} · 样本{} · 失败率{:.1}% · 状态={}",
            failure_pattern_label(pattern_id),
            stats.sample_count,
            stats.failure_rate * 100.0,
            failure_pattern_status_label(stats.status),
        ));
    }
    Some(lines.join("\n"))
}

fn failure_pattern_label(pattern: FailurePatternIdV1) -> &'static str {
    match pattern {
        FailurePatternIdV1::HighAbsorption => "高吸收",
        FailurePatternIdV1::FlowPriceConflict => "订单流与价格冲突",
        FailurePatternIdV1::OiDecline => "OI下降",
        FailurePatternIdV1::DepthAgainstPrediction => "盘口深度反向",
        FailurePatternIdV1::FlowReversal => "短长周期流量反转",
        FailurePatternIdV1::HighConfidenceLowVolatility => "高概率但低波动",
        FailurePatternIdV1::RapidRearm => "结算后快速重启",
        FailurePatternIdV1::HighAbsorptionAndOiDecline => "高吸收＋OI下降",
        FailurePatternIdV1::FlowPriceConflictAndDepthAgainst => "流价冲突＋盘口反向",
    }
}

fn failure_pattern_status_label(status: FailurePatternStatusV1) -> &'static str {
    match status {
        FailurePatternStatusV1::Insufficient => "样本不足",
        FailurePatternStatusV1::Candidate => "候选规律",
        FailurePatternStatusV1::InitiallyConfirmed => "初步确认",
    }
}

pub fn format_crowd_path_event(event: &CrowdPathDisplayEvent) -> String {
    match event {
        CrowdPathDisplayEvent::EntryZoneTouched {
            observed_at_ms,
            price,
            zone,
            buy_qty_10s,
            sell_qty_10s,
        } => {
            let flow = match (buy_qty_10s, sell_qty_10s) {
                (Some(buy), Some(sell)) if buy + sell > 0.0 => {
                    format!("近10秒主动买{buy:.2}/主动卖{sell:.2} BTC")
                }
                (Some(_), Some(_)) => "近10秒无主动成交".to_owned(),
                _ => "近10秒主动成交数据暂不可用".to_owned(),
            };
            format!(
                "[{}][触达主区] 价格{price:.2} · 区域{:.2}–{:.2} · {flow}",
                local_time(*observed_at_ms),
                zone.lower,
                zone.upper,
            )
        }
        CrowdPathDisplayEvent::PrimaryDirectionActivated {
            observed_at_ms,
            price,
            direction,
            net_qty,
            flow_share,
        } => format!(
            "[{}][方向激活] {} · 价格{price:.2} · 净主动量{net_qty:+.2} BTC · 占比{:.1}%",
            local_time(*observed_at_ms),
            forecast_direction_label(*direction),
            flow_share * 100.0,
        ),
        CrowdPathDisplayEvent::AdverseZoneTouched {
            observed_at_ms,
            price,
            zone,
        } => format!(
            "[{}][触达不利区] 价格{price:.2} · 区域{:.2}–{:.2}",
            local_time(*observed_at_ms),
            zone.lower,
            zone.upper,
        ),
        CrowdPathDisplayEvent::EntryZoneReclaimed {
            observed_at_ms,
            price,
            zone,
        } => format!(
            "[{}][收回主区] 价格{price:.2} · 区域{:.2}–{:.2}",
            local_time(*observed_at_ms),
            zone.lower,
            zone.upper,
        ),
    }
}

pub fn format_contract_card(
    symbol: &str,
    contract: &RegisteredContract,
    observed_at_ms: i64,
    advice_threshold: f64,
) -> String {
    format_contract_card_with_input(symbol, contract, observed_at_ms, advice_threshold, None)
}

pub fn format_contract_card_with_input(
    symbol: &str,
    contract: &RegisteredContract,
    observed_at_ms: i64,
    advice_threshold: f64,
    input_diagnostics: Option<&TradeReservoirDiagnosticsV1>,
) -> String {
    if let Some((estimate, path)) = contract
        .monte_carlo
        .as_ref()
        .and_then(|estimate| estimate.crowd_path.as_ref().map(|path| (estimate, path)))
    {
        return format_crowd_path_freeze_card(
            symbol,
            contract,
            estimate,
            path,
            advice_threshold,
            input_diagnostics,
        );
    }
    let primary = &contract.primary;
    let features = &primary.features;
    let resonance_sources = contract
        .resonance
        .iter()
        .flat_map(|candidate| candidate.draft.sources.iter().copied())
        .map(zone_source_label)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect::<Vec<_>>()
        .join(" / ");
    let mut lines = vec![format!(
        "┌─ {symbol} 十分钟合约 · {} · 已冻结 ─────────",
        contract_window_label(contract.window_start_ms, contract.target_ts_ms)
    )];
    if let Some(estimate) = contract.monte_carlo.as_ref() {
        if let Some(probabilities) = ready_probabilities(estimate) {
            let crowd_side = most_likely_crowd_side(probabilities.long, probabilities.short);
            let decision =
                monte_carlo_decision(probabilities.up, probabilities.down, advice_threshold);
            lines.push(format!(
                "│ 散户激活   {:.1}%",
                (probabilities.long + probabilities.short) * 100.0
            ));
            lines.push(format!(
                "│ 开仓方向   LONG {:.1}% / SHORT {:.1}% / 无效 {:.1}%",
                probabilities.long * 100.0,
                probabilities.short * 100.0,
                probabilities.inactive * 100.0,
            ));
            lines.push(format_market_transmission(estimate, crowd_side));
            lines.extend(monte_carlo_settlement_probability_lines(probabilities));
            lines.push(format!(
                "│ 决策建议   {}",
                monte_carlo_decision_label(decision, crowd_side, advice_threshold)
            ));
        } else {
            append_not_ready_block(&mut lines, &estimate.blockers);
        }
    } else {
        append_not_ready_block(&mut lines, &[]);
    }
    let window_open_price = contract
        .monte_carlo
        .as_ref()
        .map_or(f64::NAN, |estimate| estimate.window_open_price);
    lines.push(format!(
        "│ 触发基准   价格 {}",
        finite_price(window_open_price)
    ));
    lines.push("│ 观察周期   触发后完整十分钟".to_owned());
    lines.push(format!(
        "│ 散户概率   {} · 多{:.1}% / 空{:.1}% / 未激活{:.1}%",
        crowd_side_label(primary.draft.direction),
        primary.draft.crowd_probabilities.p_long * 100.0,
        primary.draft.crowd_probabilities.p_short * 100.0,
        primary.draft.crowd_probabilities.p_inactive * 100.0,
    ));
    lines.push(format!(
        "│ 主区域     {:.2}–{:.2} · {}",
        primary.draft.zone.lower,
        primary.draft.zone.upper,
        primary
            .draft
            .sources
            .iter()
            .map(|source| zone_source_label(*source))
            .collect::<Vec<_>>()
            .join(" / ")
    ));
    lines.push(if contract.resonance.is_empty() {
        "│ 区域共振   0 个".to_owned()
    } else {
        format!(
            "│ 区域共振   {} 个 · {resonance_sources}",
            contract.resonance.len()
        )
    });
    if !contract.initial_conflicts.is_empty() {
        lines.push(format!(
            "│ 同刻冲突   {} 个 · 已保留，主建议不被覆盖",
            contract.initial_conflicts.len()
        ));
    }
    lines.push(format!(
        "│ 入场快照   价格 {:.2} · 距主区域中心 {:+.1}bps",
        contract.entry_price, features.zone_distance_bps
    ));
    lines.push(format!(
        "│ 订单流     买方加速 {} · 卖方加速 {} · CVD {}",
        multiple(features.aggressive_buy_acceleration),
        multiple(features.aggressive_sell_acceleration),
        signed_value(features.cvd_delta_60s, 2, " BTC"),
    ));
    lines.push(format!("│ 持仓量     {}", oi_label(features)));
    lines.push(format!(
        "│ 市场响应   价格 {}",
        signed_value(features.price_change_60s_bps, 2, "bps"),
    ));
    lines.push(format!(
        "│ 盘口       买盘 {} · 卖盘 {} · {}",
        signed_value(features.bid_change_pct_30s, 1, "%"),
        signed_value(features.ask_change_pct_30s, 1, "%"),
        depth_pressure_label(features.depth_pressure),
    ));
    lines.push("│ 状态       首次建议冻结 · 后续只记录路径，不重新触发".to_owned());
    lines.push(format!(
        "│ 固定结算   {} · 剩余{}秒 · T0+600秒",
        local_time(contract.target_ts_ms),
        remaining_secs(contract.target_ts_ms, observed_at_ms)
    ));
    lines.push("└──────────────────────────────────────────".to_owned());
    lines.join("\n")
}

fn format_crowd_path_freeze_card(
    symbol: &str,
    contract: &RegisteredContract,
    estimate: &MonteCarloEstimateV1,
    path: &CrowdPathEstimateV1,
    _advice_threshold: f64,
    input_diagnostics: Option<&TradeReservoirDiagnosticsV1>,
) -> String {
    let direction = forecast_direction_label(path.primary_direction);
    let mut lines = vec![format!(
        "┌─ [首次冻结] {symbol} · {} · 疑似散户 {direction} ─────────",
        contract_window_label(contract.window_start_ms, contract.target_ts_ms)
    )];
    lines.push(format!(
        "│ 主开仓区       {:.2}–{:.2}",
        path.entry_zone.lower, path.entry_zone.upper
    ));
    lines.push(format!(
        "│ 预计不利区     {:.2}–{:.2}",
        path.adverse_liquidity_zone.lower, path.adverse_liquidity_zone.upper
    ));
    lines.push(format!("│ 当前价格       {:.2}", contract.entry_price));
    if let Some(probabilities) = ready_probabilities(estimate) {
        let (side, label, probability) = settlement_leader(probabilities);
        lines.push(format!(
            "│ 模型方向       {side}（{label}）{:.1}%",
            probability * 100.0
        ));
        lines.push(format!(
            "│ 方向依据       十分钟固定结算：UP {:.1}% / DOWN {:.1}%",
            probabilities.up * 100.0,
            probabilities.down * 100.0
        ));
    }
    lines.push("│".to_owned());
    lines.push("│ 无条件概率（从当前状态出发）".to_owned());
    lines.push(format!(
        "│ 触达主区       {:.1}%",
        path.p_entry_zone_touch * 100.0
    ));
    lines.push(format!(
        "│ 触达并激活{direction} {:.1}%",
        path.p_primary_activation * 100.0
    ));
    lines.push("│".to_owned());
    if let Some(joint) = &path.joint_v2 {
        lines.push("│ 完整路径概率（分母：全部有效模拟路径）".to_owned());
        lines.push(format!(
            "│ 终局关系       顺势{:.1}% · 反向{:.1}% · 未决{:.1}%",
            joint.p_follow * 100.0,
            joint.p_opposite * 100.0,
            (joint.p_flat + joint.p_unresolved) * 100.0,
        ));
        lines.push("│ 条件路径概率（仅作机制解释，不改变模型方向）".to_owned());
        lines.push("│ 统计范围       仅限已激活且有明确结算的模拟路径".to_owned());
        match (
            joint.p_follow_given_decisive_activation,
            joint.p_opposite_given_decisive_activation,
        ) {
            (Some(follow), Some(opposite)) => lines.push(format!(
                "│ 路径方向       顺势{:.1}% · 反向{:.1}%",
                follow * 100.0,
                opposite * 100.0
            )),
            _ => lines.push("│ 路径方向       明确结算路径不足".to_owned()),
        }
        lines.push(format!(
            "│ 顺势路径       {}",
            mechanism_breakdown(
                joint.p_follow_direct_given_follow,
                joint.p_follow_absorption_given_follow,
                joint.p_follow_sweep_reclaim_given_follow,
                joint.p_follow_sweep_no_reclaim_given_follow,
            )
        ));
        lines.push(format!(
            "│ 反向路径       {}",
            mechanism_breakdown(
                joint.p_opposite_direct_given_opposite,
                joint.p_opposite_absorption_given_opposite,
                joint.p_opposite_sweep_reclaim_given_opposite,
                joint.p_opposite_sweep_no_reclaim_given_opposite,
            )
        ));
        lines.push(joint_mechanism_line(
            "反向直接",
            joint.p_opposite_direct,
            joint.p_opposite_direct_given_opposite,
        ));
        lines.push(joint_mechanism_line(
            "反向吸收",
            joint.p_opposite_absorption,
            joint.p_opposite_absorption_given_opposite,
        ));
        lines.push(joint_mechanism_line(
            "反向扫后收回",
            joint.p_opposite_sweep_reclaim,
            joint.p_opposite_sweep_reclaim_given_opposite,
        ));
        lines.push(joint_mechanism_line(
            "反向扫未收回",
            joint.p_opposite_sweep_no_reclaim,
            joint.p_opposite_sweep_no_reclaim_given_opposite,
        ));
    } else {
        lines.push(format!("│ 条件机制（分母：已激活{direction}路径）"));
        match (
            path.p_follow_given_activation,
            path.p_absorb_reverse_given_activation,
            path.p_sweep_reverse_given_activation,
            path.p_direct_opposite_given_activation,
        ) {
            (Some(follow), Some(absorb), Some(sweep), Some(direct)) => {
                lines.push(format!("│ 顺势结算       {:.1}%", follow * 100.0));
                lines.push(format!("│ 吸收直接反向   {:.1}%", absorb * 100.0));
                lines.push(format!("│ 扫流动性反向   {:.1}%", sweep * 100.0));
                lines.push(format!("│ 机制不明反向   {:.1}%", direct * 100.0));
            }
            _ => lines.push("│ 条件路径不足   不生成占位概率".to_owned()),
        }
    }
    lines.push("│".to_owned());
    let path_relation = select_path_advice(path);
    lines.push(format!(
        "│ 路径解释       {}",
        path_relation_explanation(path_relation)
    ));
    if let Some(probability_line) = crowd_direction_probability_line(estimate) {
        lines.push(probability_line);
    }
    if let Some(diagnostics) = input_diagnostics {
        lines.push(format!(
            "│ 输入样本       成交{} · 买{}/卖{} · 历史{:.1}s",
            diagnostics.retained_trade_count,
            diagnostics.aggressive_buy_count,
            diagnostics.aggressive_sell_count,
            diagnostics.history_span_ms as f64 / 1_000.0,
        ));
    }
    if let Some(probabilities) = ready_probabilities(estimate) {
        lines.extend(monte_carlo_settlement_probability_lines(probabilities));
    }
    lines.push(format!(
        "│ 模拟说明       蒙特卡洛 {} 路径 · 有效{} · seed={} · 未校准",
        estimate.path_count, estimate.valid_path_count, estimate.seed,
    ));
    lines.push(format!(
        "│ 触发基准       价格 {:.2}",
        estimate.window_open_price
    ));
    lines.push("│ 观察周期       触发后完整十分钟".to_owned());
    lines.push(format!(
        "│ 固定结算       {} · T0+600秒",
        local_time(contract.target_ts_ms)
    ));
    lines.push("└──────────────────────────────────────────".to_owned());
    lines.join("\n")
}

fn crowd_direction_probability_line(estimate: &MonteCarloEstimateV1) -> Option<String> {
    let long = estimate.p_crowd_long?;
    let short = estimate.p_crowd_short?;
    let inactive = estimate.p_inactive?;
    let probabilities = [long, short, inactive];
    if probabilities
        .iter()
        .any(|value| !value.is_finite() || !(0.0..=1.0).contains(value))
        || (probabilities.iter().sum::<f64>() - 1.0).abs() > 1e-6
    {
        return None;
    }
    Some(format!(
        "│ 散户激活分布   做多{:.1}% / 做空{:.1}% / 未激活{:.1}% · 非结算概率",
        long * 100.0,
        short * 100.0,
        inactive * 100.0,
    ))
}

fn monte_carlo_settlement_probability_lines(probabilities: ReadyProbabilities) -> Vec<String> {
    let (
        main_side,
        main_label,
        main_probability,
        opponent_side,
        opponent_label,
        opponent_probability,
        interval_low,
        interval_high,
    ) = if probabilities.up >= probabilities.down {
        (
            "UP",
            "看涨",
            probabilities.up,
            "DOWN",
            "看跌",
            probabilities.down,
            probabilities.ci_low,
            probabilities.ci_high,
        )
    } else {
        (
            "DOWN",
            "看跌",
            probabilities.down,
            "UP",
            "看涨",
            probabilities.up,
            (1.0 - probabilities.ci_high).clamp(0.0, 1.0),
            (1.0 - probabilities.ci_low).clamp(0.0, 1.0),
        )
    };
    vec![
        "│ ★ 蒙特卡洛结算概率（十分钟固定结算）".to_owned(),
        format!(
            "│   主方向           {main_side}（{main_label}）{:.1}%",
            main_probability * 100.0
        ),
        format!(
            "│   对手方向         {opponent_side}（{opponent_label}）{:.1}%",
            opponent_probability * 100.0
        ),
        format!(
            "│   主方向置信区间   {main_side} {:.1}%–{:.1}%",
            interval_low * 100.0,
            interval_high * 100.0
        ),
        "│   概率状态         研究概率 · 未校准 · 非实盘指令".to_owned(),
    ]
}

const fn forecast_direction_label(direction: ForecastDirection) -> &'static str {
    match direction {
        ForecastDirection::Long => "LONG",
        ForecastDirection::Short => "SHORT",
    }
}

const fn path_relation_explanation(relation: CrowdPathAdvice) -> &'static str {
    match relation {
        CrowdPathAdvice::Follow => "顺势终局占优",
        CrowdPathAdvice::AbsorbReverse => "反向终局占优 · 吸收为主要机制",
        CrowdPathAdvice::SweepReverse => "反向终局占优 · 扫流动性为主要机制",
        CrowdPathAdvice::Opposite => "反向终局占优 · 机制分散",
        CrowdPathAdvice::Observe => "顺势与反向终局持平",
    }
}

fn joint_mechanism_line(label: &str, overall: f64, within_relation: Option<f64>) -> String {
    match within_relation {
        Some(within_relation) => format!(
            "│ {label}   总体{:.1}% · 占反向路径{:.1}%",
            overall * 100.0,
            within_relation * 100.0,
        ),
        None => format!("│ {label}   总体{:.1}% · 无反向终局路径", overall * 100.0),
    }
}

fn mechanism_breakdown(
    direct: Option<f64>,
    absorption: Option<f64>,
    sweep_reclaim: Option<f64>,
    sweep_no_reclaim: Option<f64>,
) -> String {
    match (direct, absorption, sweep_reclaim, sweep_no_reclaim) {
        (Some(direct), Some(absorption), Some(reclaim), Some(no_reclaim)) => format!(
            "直接{:.1}% · 吸收{:.1}% · 扫后收回{:.1}% · 扫未收回{:.1}%",
            direct * 100.0,
            absorption * 100.0,
            reclaim * 100.0,
            no_reclaim * 100.0,
        ),
        _ => "无对应方向路径".to_owned(),
    }
}

pub fn format_contract_conflict_line(
    contract: &RegisteredContract,
    candidate: &ContractCandidate,
    advice_threshold: f64,
) -> String {
    let frozen = contract
        .monte_carlo
        .as_ref()
        .and_then(ready_probabilities)
        .map_or_else(
            || "OBSERVE/不可用".to_owned(),
            |probabilities| {
                let decision =
                    monte_carlo_decision(probabilities.up, probabilities.down, advice_threshold);
                format!(
                    "{}/{:.1}%",
                    decision.direction_label(),
                    decision.probability(probabilities.up, probabilities.down) * 100.0
                )
            },
        );
    format!(
        "[路径冲突] {} · 当前{}概率 多{:.1}%/空{:.1}% · 原建议 {frozen} 保持冻结",
        contract_window_label(contract.window_start_ms, contract.target_ts_ms),
        crowd_side_label(candidate.draft.direction),
        candidate.draft.crowd_probabilities.p_long * 100.0,
        candidate.draft.crowd_probabilities.p_short * 100.0,
    )
}

#[derive(Clone, Copy)]
struct ReadyProbabilities {
    long: f64,
    short: f64,
    inactive: f64,
    up: f64,
    down: f64,
    ci_low: f64,
    ci_high: f64,
}

fn settlement_leader(probabilities: ReadyProbabilities) -> (&'static str, &'static str, f64) {
    if probabilities.up >= probabilities.down {
        ("UP", "看涨", probabilities.up)
    } else {
        ("DOWN", "看跌", probabilities.down)
    }
}

fn ready_probabilities(estimate: &MonteCarloEstimateV1) -> Option<ReadyProbabilities> {
    Some(ReadyProbabilities {
        long: estimate.p_crowd_long?,
        short: estimate.p_crowd_short?,
        inactive: estimate.p_inactive?,
        up: estimate.p_up?,
        down: estimate.p_down?,
        ci_low: estimate.p_up_ci_low?,
        ci_high: estimate.p_up_ci_high?,
    })
}

#[derive(Clone, Copy)]
enum SimulatedCrowdSide {
    Long,
    Short,
}

fn most_likely_crowd_side(long: f64, short: f64) -> SimulatedCrowdSide {
    if long >= short {
        SimulatedCrowdSide::Long
    } else {
        SimulatedCrowdSide::Short
    }
}

fn format_market_transmission(
    estimate: &MonteCarloEstimateV1,
    crowd_side: SimulatedCrowdSide,
) -> String {
    let (side, follow, fade) = match crowd_side {
        SimulatedCrowdSide::Long => (
            "LONG",
            estimate.p_follow_given_long,
            estimate.p_fade_given_long,
        ),
        SimulatedCrowdSide::Short => (
            "SHORT",
            estimate.p_follow_given_short,
            estimate.p_fade_given_short,
        ),
    };
    match (follow, fade) {
        (Some(follow), Some(fade)) => format!(
            "│ 市场传导   {side} · 跟随 {:.1}% / 吸收反转 {:.1}%",
            follow * 100.0,
            fade * 100.0
        ),
        _ => format!("│ 市场传导   {side} · 条件路径不足"),
    }
}

#[derive(Clone, Copy)]
enum MonteCarloDecision {
    Up,
    Down,
    Observe,
}

impl MonteCarloDecision {
    const fn direction_label(self) -> &'static str {
        match self {
            Self::Up => "UP",
            Self::Down => "DOWN",
            Self::Observe => "OBSERVE",
        }
    }

    fn probability(self, up: f64, down: f64) -> f64 {
        match self {
            Self::Up => up,
            Self::Down => down,
            Self::Observe => up.max(down),
        }
    }
}

fn monte_carlo_decision(up: f64, down: f64, threshold: f64) -> MonteCarloDecision {
    if up >= threshold && up > down {
        MonteCarloDecision::Up
    } else if down >= threshold && down > up {
        MonteCarloDecision::Down
    } else {
        MonteCarloDecision::Observe
    }
}

fn monte_carlo_decision_label(
    decision: MonteCarloDecision,
    crowd_side: SimulatedCrowdSide,
    threshold: f64,
) -> String {
    match (decision, crowd_side) {
        (MonteCarloDecision::Up, SimulatedCrowdSide::Long) => "UP · Follow crowd LONG".to_owned(),
        (MonteCarloDecision::Up, SimulatedCrowdSide::Short) => "UP · Fade crowd SHORT".to_owned(),
        (MonteCarloDecision::Down, SimulatedCrowdSide::Long) => "DOWN · Fade crowd LONG".to_owned(),
        (MonteCarloDecision::Down, SimulatedCrowdSide::Short) => {
            "DOWN · Follow crowd SHORT".to_owned()
        }
        (MonteCarloDecision::Observe, _) => {
            format!("OBSERVE · 未跨越 {:.1}% 阈值", threshold * 100.0)
        }
    }
}

fn append_not_ready_block(lines: &mut Vec<String>, blockers: &[String]) {
    lines.push("│ 散户激活   蒙特卡洛未就绪".to_owned());
    lines.push("│ 开仓方向   不可计算".to_owned());
    lines.push("│ 市场传导   不可计算".to_owned());
    lines.push("│ 合约概率   不可计算".to_owned());
    lines.push("│ 决策建议   OBSERVE · 不生成占位概率".to_owned());
    lines.push("│ 模拟区间   不可计算 · 未校准".to_owned());
    lines.push(format!(
        "│ 数据缺口   {}",
        if blockers.is_empty() {
            "冻结模拟结果缺失".to_owned()
        } else {
            blockers
                .iter()
                .map(|blocker| monte_carlo_blocker_label(blocker))
                .collect::<Vec<_>>()
                .join(" / ")
        }
    ));
}

fn monte_carlo_blocker_label(blocker: &str) -> &str {
    match blocker {
        "invalid_window_open_price" => "本轮开盘价无效",
        "invalid_signal_price" => "信号价格无效",
        "insufficient_recent_trades" => "近期逐笔成交不足",
        "insufficient_return_history" => "收益残差历史不足",
        "missing_aggressive_buy_marks" => "缺少主动买入成交样本",
        "missing_aggressive_sell_marks" => "缺少主动卖出成交样本",
        "invalid_bid_depth" => "买盘深度不可用",
        "invalid_ask_depth" => "卖盘深度不可用",
        _ => blocker,
    }
}

fn finite_price(price: f64) -> String {
    if price.is_finite() && price > 0.0 {
        format!("{price:.2}")
    } else {
        "不可用".to_owned()
    }
}

pub fn format_contract_settlement_line(result: &CrowdEntryContractSettlementResult) -> String {
    let base = &result.base;
    if !base.timely {
        return format!(
            "[结算] {} · 延迟 {}ms · 样本无效，不计胜负",
            contract_window_label(base.window_start_ms, base.target_ts_ms),
            base.lag_ms
        );
    }
    let advice = base
        .advice
        .as_ref()
        .expect("contract settlement always carries frozen advice");
    let recommendation = recommended_direction_label(advice.recommended_direction);
    let actual = base
        .event_direction
        .as_deref()
        .map(str::to_ascii_uppercase)
        .unwrap_or_else(|| "UNKNOWN".to_owned());
    let verdict = match base.advice_correct {
        Some(true) => "正确 +0.8R".to_owned(),
        Some(false) => "错误 -1R".to_owned(),
        None if advice.action == AdviceAction::Observe => "观望 · 不计方向胜负".to_owned(),
        None => "平局 · 不计胜负".to_owned(),
    };
    let probability_error = base
        .up_probability_squared_error
        .map_or_else(|| "不可计算".to_owned(), |value| format!("{value:.4}"));
    format!(
        "[结算] {} · 建议 {recommendation} · 实际 {actual} · {verdict} · 概率误差 {probability_error}",
        contract_window_label(base.window_start_ms, base.target_ts_ms)
    )
}

pub fn format_monte_carlo_settlement_line(result: &CrowdEntryMonteCarloSettlementResult) -> String {
    let window = contract_window_label(result.window_start_ms, result.target_ts_ms);
    if !result.timely {
        return format!(
            "[结算] {window} · 延迟 {}ms · 样本无效，不计概率",
            result.lag_ms
        );
    }
    let actual = result
        .event_direction
        .as_deref()
        .map(str::to_ascii_uppercase)
        .unwrap_or_else(|| "UNKNOWN".to_owned());
    let probabilities = result
        .final_probability
        .as_ref()
        .map(|probability| (probability.final_up, probability.final_down))
        .or_else(|| result.monte_carlo.p_up.zip(result.monte_carlo.p_down));
    let prediction = match probabilities {
        Some((up, down)) if up > down => Some(("UP", up)),
        Some((up, down)) if down > up => Some(("DOWN", down)),
        _ => None,
    };
    let verdict = match (prediction.map(|(direction, _)| direction), actual.as_str()) {
        (Some("UP"), "UP") | (Some("DOWN"), "DOWN") => "命中",
        (Some("UP"), "DOWN") | (Some("DOWN"), "UP") => "失败",
        (_, "FLAT") => "持平 · 不计输赢",
        _ => "不可评价",
    };
    let prediction = prediction.map_or_else(
        || "不可用".to_owned(),
        |(direction, probability)| format!("{direction} {:.1}%", probability * 100.0),
    );
    let price_change = result.settlement_price - result.signal_price;
    let price_change_bps = price_change / result.signal_price * 10_000.0;
    let brier = result
        .up_probability_squared_error
        .map_or_else(|| "不可计算".to_owned(), |value| format!("{value:.4}"));
    format!(
        "[结算：{verdict}] {window}\n\
         预测 {prediction} · 实际 {actual}\n\
         价格 {:.2} → 结算价 {:.2}（{price_change:+.2} / {price_change_bps:+.2} bps）\n\
         概率评分 Brier {brier}（越低越好）",
        result.signal_price, result.settlement_price,
    )
}

pub fn format_joint_path_settlement_line(result: &CrowdEntryJointPathSettlementResultV1) -> String {
    let signal = &result.signal;
    let window = format!(
        "{}–{}",
        local_time(signal.signal_ts_ms),
        local_time(signal.target_ts_ms)
    );
    if !result.timely {
        return format!(
            "[结算] {window} · 延迟 {}ms · 样本无效，不计概率",
            result.lag_ms
        );
    }
    let (prediction, probability) = match signal.recommended_direction {
        crate::crowd_entry::advice::EventContractDirection::Up => ("UP", signal.calibrated_p_up),
        crate::crowd_entry::advice::EventContractDirection::Down => {
            ("DOWN", signal.calibrated_p_down)
        }
    };
    let actual = result
        .actual_direction
        .map(|direction| direction.as_str().to_ascii_uppercase())
        .unwrap_or_else(|| "FLAT".to_owned());
    let verdict = match result.prediction_correct {
        Some(true) => "预测正确",
        Some(false) => "预测错误",
        None => "价格持平 · 不计方向胜负",
    };
    let brier = result
        .brier_score
        .map_or_else(|| "不可计算".to_owned(), |value| format!("{value:.4}"));
    format!(
        "[结算] {window} · 预测 {prediction} {:.1}% · 实际 {actual} · {verdict}\n\
         概率评分 Brier {brier}（越低越好；单次结果不是“误差百分比”）",
        probability * 100.0
    )
}

pub fn format_joint_path_freeze_card(symbol: &str, signal: &JointPathFrozenSignalV1) -> String {
    let direction = match signal.recommended_direction {
        EventContractDirection::Up => "UP",
        EventContractDirection::Down => "DOWN",
    };
    let mut lines = vec![
        format!(
            "┌─ [首次冻结 v6] {symbol} · {}–{} ─────────",
            local_time(signal.signal_ts_ms),
            local_time(signal.target_ts_ms),
        ),
        format!("│ 模型方向       {direction}"),
        format!(
            "│ 校准结算概率   UP {:.1}% / DOWN {:.1}%",
            signal.calibrated_p_up * 100.0,
            signal.calibrated_p_down * 100.0,
        ),
        format!(
            "│ 原始结算概率   UP {:.1}% / DOWN {:.1}%",
            signal.raw_p_up * 100.0,
            signal.raw_p_down * 100.0,
        ),
    ];
    if let Some(path) = signal.crowd_path.as_ref()
        && let Some(joint) = path.joint_v2.as_ref()
    {
        lines.push(format!(
            "│ 疑似散户方向   {} · 仅作路径参照",
            forecast_direction_label(path.primary_direction),
        ));
        lines.push(format!(
            "│ 完整路径终局   顺势{:.1}% · 反向{:.1}% · 未决{:.1}%",
            joint.p_follow * 100.0,
            joint.p_opposite * 100.0,
            (joint.p_flat + joint.p_unresolved) * 100.0,
        ));
        lines.push(joint_mechanism_line(
            "反向扫后收回",
            joint.p_opposite_sweep_reclaim,
            joint.p_opposite_sweep_reclaim_given_opposite,
        ));
    }
    lines.extend([
        format!(
            "│ 固定结算       T0={} · T0+600秒={}",
            local_time(signal.signal_ts_ms),
            local_time(signal.target_ts_ms),
        ),
        format!(
            "│ OOS验收        accepted · artifact={} · cutoff={}",
            signal.artifact_id, signal.artifact_cutoff_ms,
        ),
        format!(
            "│ 模拟质量       有效路径 {}/{} · 有效邻居 {:.2} · 延迟 {}ms",
            signal.valid_paths,
            signal.requested_paths,
            signal.effective_neighbor_count,
            signal.evaluation_latency_ms,
        ),
        format!("│ 不可变seed     {}", signal.seed),
        "│ 概率状态       研究概率 · 已校准 · 非实盘指令".to_owned(),
        "└──────────────────────────────────────────".to_owned(),
    ]);
    lines.join("\n")
}

pub fn format_crowd_path_settlement_card(
    result: &CrowdEntryMonteCarloSettlementResult,
    _advice_threshold: f64,
) -> Option<String> {
    result.monte_carlo.crowd_path.as_ref()?;
    let actual = result
        .event_direction
        .as_deref()
        .unwrap_or("不可用")
        .to_ascii_uppercase();
    let (recommended, recommended_probability) =
        match (result.monte_carlo.p_up, result.monte_carlo.p_down) {
            (Some(up), Some(down)) if up > down => ("UP", Some(up)),
            (Some(up), Some(down)) if down > up => ("DOWN", Some(down)),
            _ => ("不可用", None),
        };
    let verdict = match (recommended, actual.as_str()) {
        ("UP", "UP") | ("DOWN", "DOWN") => "命中",
        ("UP", "DOWN") | ("DOWN", "UP") => "失败",
        (_, "FLAT") => "持平 · 不计输赢",
        _ => "不可评价",
    };
    let price_change = result.settlement_price - result.window_open_price;
    let price_change_bps = price_change / result.window_open_price * 10_000.0;
    let mut lines = vec![format!(
        "┌─ [固定结算] {} · {} ─────────",
        contract_window_label(result.window_start_ms, result.target_ts_ms),
        result.contract_id
    )];
    lines.push(match recommended_probability {
        Some(probability) => format!(
            "│ 建议方向       {recommended} · 冻结概率{:.1}%",
            probability * 100.0
        ),
        None => format!("│ 建议方向       {recommended}"),
    });
    lines.push(format!("│ 实际方向       {actual}"));
    lines.push(format!("│ 预测结果       {verdict}"));
    lines.push(format!(
        "│ 结算价格       触发{:.2} · 结算{:.2}",
        result.window_open_price, result.settlement_price
    ));
    lines.push(format!(
        "│ 价格变化       {price_change:+.2} USDT · {price_change_bps:+.2} bps"
    ));
    lines.push(format!(
        "│ 结算取价       延迟{}ms · {}",
        result.lag_ms, result.price_protocol
    ));
    lines.push("└──────────────────────────────────────────".to_owned());
    Some(lines.join("\n"))
}

fn contract_window_label(window_start_ms: i64, target_ts_ms: i64) -> String {
    format!(
        "{}–{}",
        local_time(window_start_ms).trim_end_matches(":00"),
        local_time(target_ts_ms).trim_end_matches(":00")
    )
}

const fn crowd_side_label(direction: ForecastDirection) -> &'static str {
    match direction {
        ForecastDirection::Long => "多方",
        ForecastDirection::Short => "空方",
    }
}

const fn recommended_direction_label(
    direction: Option<crate::crowd_entry::advice::EventContractDirection>,
) -> &'static str {
    match direction {
        Some(crate::crowd_entry::advice::EventContractDirection::Up) => "UP",
        Some(crate::crowd_entry::advice::EventContractDirection::Down) => "DOWN",
        None => "OBSERVE",
    }
}

pub fn format_registered_block(data: CrowdEntryDisplayData<'_>) -> String {
    let mut lines = vec![format!(
        "┌─ {} ─────────────────────",
        crowd_zone_title(data.draft.direction)
    )];
    lines.extend(common_evidence_lines(&data));
    lines.push("│ 依据       蒙特卡洛概率分布".to_owned());
    if let Some(advice) = data.advice {
        lines.extend(advice_lines(advice));
    }
    lines.push(format!(
        "│ 结算       {} · 剩余{}秒 · 固定十分钟",
        local_time(data.draft.target_ts_ms),
        remaining_secs(data.draft.target_ts_ms, data.observed_at_ms),
    ));
    lines.push(if data.advice.is_some() {
        "│ 状态       已登记 · 建议与结构概率冻结 · 后续只记录路径".to_owned()
    } else {
        "│ 状态       已登记 · 首次方向冻结 · 后续只记录路径".to_owned()
    });
    lines.push("└────────────────────────────────────────".to_owned());
    lines.join("\n")
}

pub fn format_reversal_block(data: CrowdEntryDisplayData<'_>, frozen: ForecastDirection) -> String {
    let mut lines = vec!["┌─ 首次反向证据 ───────────────────────────".to_owned()];
    lines.push(format!(
        "│ 区域       {:.2}–{:.2}",
        data.draft.zone.lower, data.draft.zone.upper
    ));
    lines.push(format!("│ 冻结方向   {}", crowd_entry_label(frozen)));
    lines.push(format!(
        "│ 当前概率   {} · 多{:.1}% / 空{:.1}% / 未激活{:.1}%",
        intent_strength_label(data.draft.direction),
        data.draft.crowd_probabilities.p_long * 100.0,
        data.draft.crowd_probabilities.p_short * 100.0,
        data.draft.crowd_probabilities.p_inactive * 100.0,
    ));
    lines.extend(market_evidence_lines(&data));
    lines.push("│ 当前依据   蒙特卡洛概率迁移".to_owned());
    lines.push(format!(
        "│ 结算       {} · 剩余{}秒 · 固定十分钟",
        local_time(data.draft.target_ts_ms),
        remaining_secs(data.draft.target_ts_ms, data.observed_at_ms),
    ));
    lines.push(
        "│ 处理       只更新路径 · 不重复登记 · 建议与结构概率保持首次冻结 · 结算时间不变"
            .to_owned(),
    );
    lines.push("└────────────────────────────────────────".to_owned());
    lines.join("\n")
}

pub fn format_conflict_block(data: CrowdEntryDisplayData<'_>) -> String {
    let mut lines = vec!["┌─ 多空证据冲突 ───────────────────────────".to_owned()];
    lines.push(format!(
        "│ 区域       {:.2}–{:.2}",
        data.draft.zone.lower, data.draft.zone.upper
    ));
    lines.push(format!(
        "│ 判断       多{:.1}% / 空{:.1}% / 未激活{:.1}% · 方向不明 · 不登记",
        data.draft.crowd_probabilities.p_long * 100.0,
        data.draft.crowd_probabilities.p_short * 100.0,
        data.draft.crowd_probabilities.p_inactive * 100.0,
    ));
    lines.extend(market_evidence_lines(&data));
    lines.push("│ 依据       概率间隔不足".to_owned());
    lines.push(format!(
        "│ 结算窗口   {} · 剩余{}秒",
        local_time(data.draft.target_ts_ms),
        remaining_secs(data.draft.target_ts_ms, data.observed_at_ms),
    ));
    lines.push("└────────────────────────────────────────".to_owned());
    lines.join("\n")
}

fn common_evidence_lines(data: &CrowdEntryDisplayData<'_>) -> Vec<String> {
    let mut lines = vec![format!(
        "│ 区域       {:.2}–{:.2}",
        data.draft.zone.lower, data.draft.zone.upper
    )];
    lines.push(format!(
        "│ 当前价格   {:.2} · {} · 距中心 {:+.1}bps",
        data.features.current_price,
        if data.features.inside_zone {
            "位于区域内"
        } else {
            "位于区域外"
        },
        data.features.zone_distance_bps,
    ));
    lines.push(format!(
        "│ 判断       {} · 多{:.1}% / 空{:.1}% / 未激活{:.1}%",
        intent_strength_label(data.draft.direction),
        data.draft.crowd_probabilities.p_long * 100.0,
        data.draft.crowd_probabilities.p_short * 100.0,
        data.draft.crowd_probabilities.p_inactive * 100.0,
    ));
    lines.extend(market_evidence_lines(data));
    lines
}

fn market_evidence_lines(data: &CrowdEntryDisplayData<'_>) -> Vec<String> {
    vec![
        format!(
            "│ 订单流     买方加速 {} · 卖方加速 {}",
            multiple(data.features.aggressive_buy_acceleration),
            multiple(data.features.aggressive_sell_acceleration),
        ),
        format!(
            "│ CVD/价格   60秒CVD {} · 60秒位移 {}",
            signed_value(data.features.cvd_delta_60s, 2, " BTC"),
            signed_value(data.features.price_change_60s_bps, 2, "bps"),
        ),
        format!("│ OI         {}", oi_label(data.features)),
        format!(
            "│ 盘口       买盘变化 {} · 卖盘变化 {} · {}",
            signed_value(data.features.bid_change_pct_30s, 1, "%"),
            signed_value(data.features.ask_change_pct_30s, 1, "%"),
            depth_pressure_label(data.features.depth_pressure),
        ),
        format!(
            "│ 区域来源   {}",
            data.draft
                .sources
                .iter()
                .map(|source| zone_source_label(*source))
                .collect::<Vec<_>>()
                .join(" + ")
        ),
    ]
}

fn advice_lines(advice: &StructuralAdviceV1) -> Vec<String> {
    vec![
        format!("│ 研究建议   {}", advice_action_label(advice.action)),
        format!(
            "│ 结构概率   UP {:.1}% / DOWN {:.1}%",
            advice.structural_up_probability * 100.0,
            advice.structural_down_probability * 100.0,
        ),
        "│ 概率性质   当前区域结构测算 · 未经过历史校准".to_owned(),
        format!(
            "│ 触发依据   {}",
            advice
                .reason_codes
                .iter()
                .map(|reason| advice_reason_label(reason))
                .collect::<Vec<_>>()
                .join(" + ")
        ),
        format!("│ 数据折扣   {}", advice_missing_label(advice)),
    ]
}

const fn advice_action_label(action: AdviceAction) -> &'static str {
    match action {
        AdviceAction::FollowUp => "UP · 跟随散户买方订单流",
        AdviceAction::FollowDown => "DOWN · 跟随散户卖方订单流",
        AdviceAction::FadeUp => "UP · 散户空单遭到吸收，反向处理",
        AdviceAction::FadeDown => "DOWN · 散户多单遭到吸收，反向处理",
        AdviceAction::Observe => "观望 · 当前结构不足以给出方向",
    }
}

fn advice_reason_label(reason: &str) -> &str {
    match reason {
        "price_up" => "价格上移",
        "price_down" => "价格下移",
        "buy_depth_strengthening" => "买方深度增强",
        "sell_depth_strengthening" => "卖方深度增强",
        "ask_liquidity_withdrawal" => "卖盘撤出",
        "bid_liquidity_withdrawal" => "买盘撤出",
        "response_neutral" => "市场响应中性",
        _ => reason,
    }
}

fn advice_missing_label(advice: &StructuralAdviceV1) -> String {
    if advice.missing_data_codes.is_empty() {
        return "无 · 数据完整".to_owned();
    }
    let missing = advice
        .missing_data_codes
        .iter()
        .map(|code| match code.as_str() {
            "oi" => "OI不可用",
            "depth" => "盘口深度不可用",
            _ => code,
        })
        .collect::<Vec<_>>()
        .join(" + ");
    format!("{missing} · 概率已向50%收缩")
}

fn multiple(value: Option<f64>) -> String {
    value.map_or_else(|| "不可用".to_owned(), |value| format!("{value:.2}x"))
}

fn signed_value(value: Option<f64>, precision: usize, suffix: &str) -> String {
    value.map_or_else(
        || "不可用".to_owned(),
        |value| format!("{value:+.*}{suffix}", precision),
    )
}

fn oi_label(features: &ZoneFeaturesV1) -> String {
    if features.oi_is_stale {
        return features.oi_age_ms.map_or_else(
            || "已过期".to_owned(),
            |age| format!("已过期 · 数据年龄 {:.1}s", age as f64 / 1_000.0),
        );
    }
    let Some(change) = features.oi_change_pct else {
        return "不可用".to_owned();
    };
    features.oi_age_ms.map_or_else(
        || format!("{change:+.3}%"),
        |age| format!("{change:+.3}% · 数据年龄 {:.1}s", age as f64 / 1_000.0),
    )
}

fn remaining_secs(target_ts_ms: i64, observed_at_ms: i64) -> i64 {
    target_ts_ms
        .saturating_sub(observed_at_ms)
        .max(0)
        .div_euclid(1_000)
}

fn local_time(timestamp_ms: i64) -> String {
    Local
        .timestamp_millis_opt(timestamp_ms)
        .single()
        .map(|timestamp| timestamp.format("%H:%M:%S").to_string())
        .unwrap_or_else(|| timestamp_ms.to_string())
}

const fn crowd_zone_title(direction: ForecastDirection) -> &'static str {
    match direction {
        ForecastDirection::Long => "疑似散户多单开仓区",
        ForecastDirection::Short => "疑似散户空单开仓区",
    }
}

const fn crowd_entry_label(direction: ForecastDirection) -> &'static str {
    match direction {
        ForecastDirection::Long => "疑似散户多单开仓",
        ForecastDirection::Short => "疑似散户空单开仓",
    }
}

const fn intent_strength_label(direction: ForecastDirection) -> &'static str {
    match direction {
        ForecastDirection::Long => "激进买方开仓意图更强",
        ForecastDirection::Short => "激进卖方开仓意图更强",
    }
}

const fn zone_source_label(source: ZoneSource) -> &'static str {
    match source {
        ZoneSource::Round => "整数关口",
        ZoneSource::HalfRound => "半整数关口",
        ZoneSource::RangeHigh => "区间高点",
        ZoneSource::RangeLow => "区间低点",
        ZoneSource::WindowHigh => "窗口高点",
        ZoneSource::WindowLow => "窗口低点",
        ZoneSource::VolumePoc => "成交量控制点",
        ZoneSource::VolumeValueHigh => "成交量价值区上沿",
        ZoneSource::VolumeValueLow => "成交量价值区下沿",
        ZoneSource::HighVolumeNode => "高成交量节点",
    }
}

const fn depth_pressure_label(pressure: DepthPressure) -> &'static str {
    match pressure {
        DepthPressure::BuyStrengthening => "买方增强",
        DepthPressure::SellStrengthening => "卖方增强",
        DepthPressure::Mixed => "多空混合",
        DepthPressure::Unavailable => "不可用",
    }
}

pub const fn format_exit_line() -> &'static str {
    "[退出] Crowd Entry 已停止"
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use crate::crowd_entry::{
        calibration::{FinalProbabilityEstimateV1, ProbabilityCalibrationStatusV1},
        contract::{
            CandidateEligibilityV1, ContractBook, ContractBookUpdate, ContractCandidate,
            ContractCandidateBatch,
        },
        display::{
            CrowdEntryDisplayData, format_conflict_block, format_exit_line, format_ready_line,
            format_registered_block, format_reversal_block,
        },
        features::ZoneFeaturesV1,
        forecast::{ForecastDirection, ForecastDraft, ForecastId, ZoneBand, ZoneId, ZoneSource},
        monte_carlo::{MonteCarloEstimateV1, MonteCarloParameterSnapshotV1},
        path_display_state::CrowdPathDisplayEvent,
        path_monte_carlo::{CrowdPathCounts, CrowdPathOutcome},
        probability::CrowdProbabilitiesV1,
        settlement::{
            CrowdEntryMonteCarloSettlementPayload, CrowdEntryMonteCarloSettlementResult,
            contract_task_draft, resolve_crowd_entry_contract_payload,
            resolve_crowd_entry_monte_carlo_payload,
        },
    };
    use crate::liquidity::domain::types::DepthPressure;
    use crate::settlement::SettlementEvidence;

    fn draft(direction: ForecastDirection) -> ForecastDraft {
        let zone = ZoneBand::normalized(100_000.0, 5.0).unwrap();
        let zone_id = ZoneId::new(1_650_000, zone, ZoneSource::RangeHigh).unwrap();
        ForecastDraft {
            forecast_id: ForecastId::new(&zone_id, direction),
            zone_id,
            zone,
            sources: vec![
                ZoneSource::RangeHigh,
                ZoneSource::VolumeValueHigh,
                ZoneSource::HighVolumeNode,
            ],
            direction,
            crowd_probabilities: match direction {
                ForecastDirection::Long => CrowdProbabilitiesV1::new(0.7, 0.2, 0.1).unwrap(),
                ForecastDirection::Short => CrowdProbabilitiesV1::new(0.2, 0.7, 0.1).unwrap(),
            },
            signal_ts_ms: 1_650_000,
            window_start_ms: 1_650_000,
            target_ts_ms: 2_250_000,
            entry_price: 100_000.0,
        }
    }

    fn features() -> ZoneFeaturesV1 {
        ZoneFeaturesV1 {
            observed_at_ms: 1_650_000,
            snapshot_age_ms: 20,
            max_snapshot_age_ms: 2_000,
            remaining_window_ms: 150_000,
            current_price: 100_000.0,
            zone_distance_bps: -1.6,
            inside_zone: true,
            trade_flow_available: true,
            aggressive_buy_acceleration: Some(2.0),
            aggressive_sell_acceleration: Some(0.73),
            cvd_delta_60s: Some(30.0),
            price_change_60s_bps: Some(3.2),
            oi_change_pct: Some(0.2),
            oi_age_ms: Some(4_200),
            oi_is_stale: false,
            bid_change_pct_30s: Some(6.3),
            ask_change_pct_30s: Some(-12.0),
            depth_pressure: DepthPressure::BuyStrengthening,
        }
    }

    fn registered_contract() -> crate::crowd_entry::contract::RegisteredContract {
        let primary_draft = draft(ForecastDirection::Long);
        let primary = ContractCandidate {
            draft: primary_draft,
            eligibility: CandidateEligibilityV1 {
                blockers: Vec::new(),
                registration_eligible: true,
            },
            features: features(),
        };
        let mut resonance = primary.clone();
        resonance.draft.zone = ZoneBand::normalized(100_200.0, 5.0).unwrap();
        resonance.draft.zone_id =
            ZoneId::new(1_650_000, resonance.draft.zone, ZoneSource::VolumePoc).unwrap();
        resonance.draft.forecast_id =
            ForecastId::new(&resonance.draft.zone_id, ForecastDirection::Long);
        resonance.draft.sources = vec![ZoneSource::VolumePoc];
        resonance.features.zone_distance_bps = -20.0;
        let mut book = ContractBook::default();
        let updates = book
            .observe_batch_with_monte_carlo(
                ContractCandidateBatch::new(vec![resonance, primary]).unwrap(),
                |_| {
                    let mut estimate = MonteCarloEstimateV1::ready(
                        77,
                        20_000,
                        100_000.0,
                        100_000.0,
                        0.70,
                        0.20,
                        0.10,
                        0.63,
                        0.37,
                        0.60,
                        0.66,
                        MonteCarloParameterSnapshotV1::default(),
                    )?;
                    estimate.p_follow_given_long = Some(0.42);
                    estimate.p_fade_given_long = Some(0.58);
                    estimate.p_follow_given_short = Some(0.55);
                    estimate.p_fade_given_short = Some(0.45);
                    let mut counts = CrowdPathCounts::default();
                    for _ in 0..272 {
                        counts.record(CrowdPathOutcome::Follow, true, true, false);
                    }
                    for _ in 0..82 {
                        counts.record(CrowdPathOutcome::AbsorbReverse, true, true, false);
                    }
                    for _ in 0..245 {
                        counts.record(CrowdPathOutcome::SweepReverse, true, true, true);
                    }
                    for _ in 0..81 {
                        counts.record(CrowdPathOutcome::DirectOpposite, true, true, false);
                    }
                    for _ in 0..140 {
                        counts.record(CrowdPathOutcome::Unresolved, true, false, false);
                    }
                    for _ in 0..180 {
                        counts.record(CrowdPathOutcome::Unresolved, false, false, false);
                    }
                    estimate.crowd_path = Some(counts.into_estimate(
                        ForecastDirection::Long,
                        ZoneBand::normalized(100_000.0, 5.0).unwrap(),
                        ZoneBand::normalized(99_800.0, 5.0).unwrap(),
                    )?);
                    Ok(estimate)
                },
            )
            .unwrap();
        let ContractBookUpdate::Registered(contract) = updates.into_iter().next().unwrap() else {
            panic!("expected registration");
        };
        *contract
    }

    #[test]
    fn operational_events_are_concise_chinese_lines() {
        assert_eq!(
            format_ready_line("BTCUSDT", Path::new("logs/crowd_entry_forecast")),
            "[就绪] Crowd Entry · BTCUSDT · 十分钟研究 · 输出 logs/crowd_entry_forecast"
        );
        assert_eq!(format_exit_line(), "[退出] Crowd Entry 已停止");
        assert_eq!(
            super::format_monte_carlo_warmup_line(&super::MonteCarloWarmupDisplayV1 {
                trade_count: 14,
                required_trade_count: 20,
                residual_count: 13,
                required_residual_count: 19,
                aggressive_buy_count: 8,
                aggressive_sell_count: 6,
                history_span_ms: 7_400,
                execution_grade: true,
            }),
            "[预热] 成交 14/20 · 残差 13/19 · 主动买 8 · 主动卖 6 · 历史 7.4s · 盘口完整"
        );
    }

    #[test]
    fn pending_probability_line_is_a_compact_monte_carlo_heartbeat() {
        let line = super::format_monte_carlo_heartbeat_line(&super::MonteCarloHeartbeatDisplayV1 {
            p_up: Some(0.507),
            p_down: Some(0.493),
            status: super::MonteCarloHeartbeatStatusV1::Observing,
        });

        assert_eq!(line, "[保活] MC UP 50.7% / DOWN 49.3% · 状态=观察中");
    }

    #[test]
    fn frozen_probability_heartbeat_marks_awaiting_settlement() {
        let line = super::format_monte_carlo_heartbeat_line(&super::MonteCarloHeartbeatDisplayV1 {
            p_up: Some(0.34),
            p_down: Some(0.66),
            status: super::MonteCarloHeartbeatStatusV1::FrozenAwaitingSettlement,
        });

        assert_eq!(line, "[保活] MC UP 34.0% / DOWN 66.0% · 状态=冻结待结算");
    }

    #[test]
    fn not_ready_heartbeat_does_not_invent_probabilities() {
        let line = super::format_monte_carlo_heartbeat_line(&super::MonteCarloHeartbeatDisplayV1 {
            p_up: None,
            p_down: None,
            status: super::MonteCarloHeartbeatStatusV1::WarmingUp,
        });

        assert_eq!(line, "[保活] MC 未就绪 · 状态=数据预热中");
    }

    #[test]
    fn pending_probability_heartbeat_keeps_up_down_order() {
        let line = super::format_monte_carlo_heartbeat_line(&super::MonteCarloHeartbeatDisplayV1 {
            p_up: Some(0.458),
            p_down: Some(0.542),
            status: super::MonteCarloHeartbeatStatusV1::Observing,
        });

        assert_eq!(line, "[保活] MC UP 45.8% / DOWN 54.2% · 状态=观察中");
    }

    #[test]
    fn registration_block_explains_crowd_side_and_raw_evidence() {
        let draft = draft(ForecastDirection::Long);
        let features = features();
        let advice = registered_contract().advice;
        let block = format_registered_block(CrowdEntryDisplayData {
            draft: &draft,
            features: &features,
            advice: Some(&advice),
            observed_at_ms: 1_650_000,
        });

        assert!(block.contains("疑似散户多单开仓区"));
        assert!(block.contains("多70.0% / 空20.0%"));
        assert!(block.contains("买方加速 2.00x"));
        assert!(block.contains("60秒CVD +30.00 BTC"));
        assert!(block.contains("OI         +0.200%"));
        assert!(block.contains("卖盘变化 -12.0%"));
        assert!(block.contains("区间高点"));
        assert!(block.contains("买方加速"));
        assert!(block.contains("固定十分钟"));
        assert!(block.contains("后续只记录路径"));
        assert!(block.contains("研究建议   UP · 跟随散户买方订单流"));
        assert!(block.contains(&format!(
            "结构概率   UP {:.1}% / DOWN {:.1}%",
            advice.structural_up_probability * 100.0,
            advice.structural_down_probability * 100.0,
        )));
        assert!(block.contains("当前区域结构测算 · 未经过历史校准"));
        assert!(block.contains("蒙特卡洛概率"));
        assert!(block.contains("建议与结构概率冻结"));
    }

    #[test]
    fn short_reversal_and_conflict_are_explicit_data_blocks() {
        let mut draft = draft(ForecastDirection::Short);
        draft.crowd_probabilities = CrowdProbabilitiesV1::new(0.25, 0.65, 0.10).unwrap();
        let features = features();
        let data = CrowdEntryDisplayData {
            draft: &draft,
            features: &features,
            advice: None,
            observed_at_ms: 1_650_000,
        };
        let reversal = format_reversal_block(data, ForecastDirection::Long);

        assert!(reversal.contains("首次反向证据"));
        assert!(reversal.contains("冻结方向   疑似散户多单开仓"));
        assert!(reversal.contains("当前概率   激进卖方开仓意图更强"));
        assert!(reversal.contains("不重复登记"));
        assert!(reversal.contains("建议与结构概率保持首次冻结"));
        assert!(!reversal.contains("研究建议"));

        draft.crowd_probabilities = CrowdProbabilitiesV1::new(0.45, 0.45, 0.10).unwrap();
        let conflict = format_conflict_block(CrowdEntryDisplayData {
            draft: &draft,
            features: &features,
            advice: None,
            observed_at_ms: 1_650_000,
        });
        assert!(conflict.contains("多空证据冲突"));
        assert!(conflict.contains("多45.0% / 空45.0%"));
        assert!(conflict.contains("方向不明 · 不登记"));
        assert!(!conflict.contains("direction="));
    }

    #[test]
    fn unavailable_and_stale_oi_are_not_formatted_as_zero() {
        let draft = draft(ForecastDirection::Long);
        let mut missing = features();
        missing.oi_change_pct = None;
        missing.oi_age_ms = None;
        let missing_block = format_registered_block(CrowdEntryDisplayData {
            draft: &draft,
            features: &missing,
            advice: None,
            observed_at_ms: 1_650_000,
        });
        assert!(missing_block.contains("OI         不可用"));

        missing.oi_is_stale = true;
        missing.oi_age_ms = Some(130_000);
        let stale_block = format_registered_block(CrowdEntryDisplayData {
            draft: &draft,
            features: &missing,
            advice: None,
            observed_at_ms: 1_650_000,
        });
        assert!(stale_block.contains("OI         已过期 · 数据年龄 130.0s"));
    }

    #[test]
    fn monte_carlo_contract_card_is_one_quiet_path_decision_snapshot() {
        let contract = registered_contract();
        let diagnostics = crate::crowd_entry::trade_reservoir::TradeReservoirDiagnosticsV1 {
            retained_trade_count: 24,
            residual_count: 23,
            aggressive_buy_count: 13,
            aggressive_sell_count: 11,
            history_span_ms: 18_400,
            ..Default::default()
        };

        let card = super::format_contract_card_with_input(
            "BTCUSDT",
            &contract,
            1_650_000,
            0.57,
            Some(&diagnostics),
        );

        assert!(card.contains("[首次冻结] BTCUSDT"));
        assert!(card.contains("疑似散户 LONG"));
        assert!(card.contains("主开仓区"));
        assert!(card.contains("预计不利区"));
        assert!(card.contains("当前价格"));
        assert!(card.contains("无条件概率（从当前状态出发）"));
        assert!(card.contains("触达主区       82.0%"));
        assert!(card.contains("触达并激活LONG 68.0%"));
        assert!(card.contains("完整路径概率（分母：全部有效模拟路径）"));
        assert!(card.contains("终局关系       顺势27.2% · 反向40.8% · 未决32.0%"));
        assert!(card.contains("条件路径概率（仅作机制解释，不改变模型方向）"));
        assert!(card.contains("顺势40.0% · 反向60.0%"));
        assert!(card.contains("顺势路径       直接100.0%"));
        assert!(card.contains("反向路径       直接19.9% · 吸收20.1% · 扫后收回60.0%"));
        assert!(card.contains("反向扫后收回   总体24.5% · 占反向路径60.0%"));
        assert!(card.contains("模型方向       UP（看涨）63.0%"));
        assert!(card.contains("方向依据       十分钟固定结算：UP 63.0% / DOWN 37.0%"));
        assert!(card.contains("路径解释       反向终局占优 · 扫流动性为主要机制"));
        assert!(!card.contains("人工建议"));
        assert!(!card.contains("判断依据"));
        assert!(card.contains("散户激活分布   做多70.0% / 做空20.0% / 未激活10.0% · 非结算概率"));
        assert!(card.contains("输入样本       成交24 · 买13/卖11 · 历史18.4s"));
        assert!(card.contains("★ 蒙特卡洛结算概率（十分钟固定结算）"));
        assert!(card.contains("主方向           UP（看涨）63.0%"));
        assert!(card.contains("对手方向         DOWN（看跌）37.0%"));
        assert!(card.contains("主方向置信区间   UP 60.0%–66.0%"));
        assert!(card.contains("概率状态         研究概率 · 未校准 · 非实盘指令"));
        assert!(!card.contains("散户方向概率"));
        assert!(card.contains("模拟说明       蒙特卡洛 20000 路径 · 有效20000 · seed=77 · 未校准"));
        assert!(!card.contains("原始触发证据"));
        assert!(!card.contains("原始打分"));
        assert!(card.contains("│ 触发基准       价格 100000.00"));
        assert!(card.contains("│ 观察周期       触发后完整十分钟"));
        assert!(card.contains(&format!(
            "│ 固定结算       {} · T0+600秒",
            super::local_time(contract.target_ts_ms)
        )));
        assert!(!card.contains("本轮开盘"));
        assert!(!card.contains("十分钟边界"));
        assert!(!card.contains("│ 散户激活   "));
        assert!(!card.contains("开仓方向"));
        assert_eq!(card.matches("┌─").count(), 1);
    }

    #[test]
    fn monte_carlo_card_marks_down_as_bearish_dominant_side() {
        let mut contract = registered_contract();
        let estimate = contract.monte_carlo.as_mut().expect("monte carlo");
        estimate.p_up = Some(0.41);
        estimate.p_down = Some(0.59);
        estimate.p_up_ci_low = Some(0.371);
        estimate.p_up_ci_high = Some(0.439);

        let card = super::format_contract_card("BTCUSDT", &contract, 1_650_000, 0.57);

        assert!(card.contains("主方向           DOWN（看跌）59.0%"));
        assert!(card.contains("对手方向         UP（看涨）41.0%"));
        assert!(card.contains("主方向置信区间   DOWN 56.1%–62.9%"));
        assert!(card.contains("概率状态         研究概率 · 未校准 · 非实盘指令"));
    }

    #[test]
    fn crowd_direction_probability_requires_one_valid_normalized_triple() {
        let mut estimate = MonteCarloEstimateV1::ready(
            77,
            20_000,
            99_900.0,
            100_000.0,
            0.2194,
            0.3964,
            0.3842,
            0.63,
            0.37,
            0.60,
            0.66,
            MonteCarloParameterSnapshotV1::default(),
        )
        .unwrap();
        assert_eq!(
            super::crowd_direction_probability_line(&estimate).as_deref(),
            Some("│ 散户激活分布   做多21.9% / 做空39.6% / 未激活38.4% · 非结算概率")
        );

        estimate.p_crowd_long = None;
        assert!(super::crowd_direction_probability_line(&estimate).is_none());
        estimate.p_crowd_long = Some(f64::NAN);
        assert!(super::crowd_direction_probability_line(&estimate).is_none());
        estimate.p_crowd_long = Some(1.1);
        assert!(super::crowd_direction_probability_line(&estimate).is_none());
        estimate.p_crowd_long = Some(0.2);
        estimate.p_crowd_short = Some(0.2);
        estimate.p_inactive = Some(0.2);
        assert!(super::crowd_direction_probability_line(&estimate).is_none());
    }

    #[test]
    fn path_event_lines_show_concrete_price_zone_and_flow_data() {
        let entry = ZoneBand::normalized(100_000.0, 5.0).unwrap();
        let adverse = ZoneBand::normalized(99_800.0, 5.0).unwrap();
        let touch = super::format_crowd_path_event(&CrowdPathDisplayEvent::EntryZoneTouched {
            observed_at_ms: 1_650_000,
            price: 100_010.0,
            zone: entry,
            buy_qty_10s: Some(42.1),
            sell_qty_10s: Some(18.6),
        });
        let activation =
            super::format_crowd_path_event(&CrowdPathDisplayEvent::PrimaryDirectionActivated {
                observed_at_ms: 1_651_000,
                price: 100_012.0,
                direction: ForecastDirection::Long,
                net_qty: 23.5,
                flow_share: 0.387,
            });
        let adverse_touch =
            super::format_crowd_path_event(&CrowdPathDisplayEvent::AdverseZoneTouched {
                observed_at_ms: 1_652_000,
                price: 99_805.0,
                zone: adverse,
            });
        let reclaim = super::format_crowd_path_event(&CrowdPathDisplayEvent::EntryZoneReclaimed {
            observed_at_ms: 1_653_000,
            price: 99_960.0,
            zone: entry,
        });

        assert!(touch.contains("[触达主区]"));
        assert!(touch.contains("价格100010.00"));
        assert!(touch.contains("近10秒主动买42.10/主动卖18.60 BTC"));
        assert!(touch.contains(&format!("{:.2}–{:.2}", entry.lower, entry.upper)));
        assert!(activation.contains("[方向激活] LONG"));
        assert!(activation.contains("净主动量+23.50 BTC"));
        assert!(activation.contains("占比38.7%"));
        assert!(adverse_touch.contains("[触达不利区]"));
        assert!(adverse_touch.contains(&format!("{:.2}–{:.2}", adverse.lower, adverse.upper)));
        assert!(reclaim.contains("[收回主区]"));
        assert!(reclaim.contains("价格99960.00"));
        assert!(!touch.contains('\n'));
        assert!(!activation.contains('\n'));
    }

    #[test]
    fn zero_touch_flow_is_described_instead_of_printed_as_fake_quantity() {
        let touch = super::format_crowd_path_event(&CrowdPathDisplayEvent::EntryZoneTouched {
            observed_at_ms: 1_650_000,
            price: 100_010.0,
            zone: ZoneBand::normalized(100_000.0, 5.0).unwrap(),
            buy_qty_10s: Some(0.0),
            sell_qty_10s: Some(0.0),
        });

        assert!(touch.contains("近10秒无主动成交"));
        assert!(!touch.contains("买0.00/卖0.00 BTC"));
    }

    #[test]
    fn unavailable_touch_flow_is_not_presented_as_zero() {
        let touch = super::format_crowd_path_event(&CrowdPathDisplayEvent::EntryZoneTouched {
            observed_at_ms: 1_650_000,
            price: 100_010.0,
            zone: ZoneBand::normalized(100_000.0, 5.0).unwrap(),
            buy_qty_10s: None,
            sell_qty_10s: None,
        });

        assert!(touch.contains("近10秒主动成交数据暂不可用"));
        assert!(!touch.contains("0.00/"));
    }

    #[test]
    fn not_ready_contract_card_lists_data_blockers_without_fake_probability() {
        let mut contract = registered_contract();
        contract.monte_carlo = Some(
            MonteCarloEstimateV1::not_ready(
                77,
                20_000,
                99_900.0,
                100_000.0,
                vec![
                    "insufficient_recent_trades".to_owned(),
                    "invalid_bid_depth".to_owned(),
                ],
                MonteCarloParameterSnapshotV1::default(),
            )
            .unwrap(),
        );

        let card = super::format_contract_card("BTCUSDT", &contract, 1_650_000, 0.57);

        assert!(card.contains("蒙特卡洛未就绪"));
        assert!(card.contains("近期逐笔成交不足"));
        assert!(card.contains("买盘深度不可用"));
        assert!(card.contains("决策建议   OBSERVE · 不生成占位概率"));
        assert!(!card.contains("合约概率   UP"));
        assert!(!card.contains("50.0% / DOWN 50.0%"));
        assert!(!card.contains("结构概率"));
    }

    #[test]
    fn v2_conflict_and_settlement_are_single_information_dense_lines() {
        let mut contract = registered_contract();
        contract.signal_ts_ms = 1_600_000;
        contract.window_start_ms = 1_200_000;
        contract.target_ts_ms = 1_800_000;
        let mut opposite = contract.primary.clone();
        opposite.draft.direction = ForecastDirection::Short;
        opposite.draft.crowd_probabilities = CrowdProbabilitiesV1::new(0.1, 0.8, 0.1).unwrap();
        let conflict = super::format_contract_conflict_line(&contract, &opposite, 0.57);
        assert!(conflict.contains("[路径冲突]"));
        assert!(conflict.contains("空方概率 多10.0%/空80.0%"));
        assert!(conflict.contains("原建议 UP"));
        assert!(!conflict.contains('\n'));

        let task = contract_task_draft(&contract, 5_000).unwrap();
        let payload = serde_json::from_value(task.payload_json).unwrap();
        let result = resolve_crowd_entry_contract_payload(
            &payload,
            &SettlementEvidence {
                settlement_id: task.settlement_id,
                aggregate_trade_id: 7,
                source: "binance_agg_trade".to_owned(),
                target_ts_ms: 1_800_000,
                actual_ts_ms: 1_800_001,
                price: 99_900.0,
                lag_ms: 1,
                timely: true,
                aggressive_buy: Some(false),
                high_price: Some(100_020.0),
                high_ts_ms: Some(1_700_000),
                low_price: Some(99_850.0),
                low_ts_ms: Some(1_750_000),
            },
        )
        .unwrap();
        let settlement = super::format_contract_settlement_line(&result);
        assert!(settlement.contains("[结算]"));
        assert!(settlement.contains("建议 UP"));
        assert!(settlement.contains("实际 DOWN"));
        assert!(settlement.contains("错误 -1R"));
        assert!(settlement.contains("概率误差"));
        assert!(!settlement.contains('\n'));
    }

    fn monte_carlo_settlement_result(
        settlement_price: f64,
        timely: bool,
    ) -> CrowdEntryMonteCarloSettlementResult {
        let estimate = MonteCarloEstimateV1::ready(
            77,
            20_000,
            100.0,
            100.0,
            0.70,
            0.20,
            0.10,
            0.57,
            0.43,
            0.54,
            0.61,
            MonteCarloParameterSnapshotV1::default(),
        )
        .unwrap();
        let payload = CrowdEntryMonteCarloSettlementPayload {
            horizon_protocol: crate::crowd_entry::horizon::SIGNAL_RELATIVE_HORIZON_PROTOCOL
                .to_owned(),
            contract_id: "crowd-entry-signal-10m:v1:1600000:2200000".to_owned(),
            forecast_id: "crowd-entry-contract-v3:1600000:2200000".to_owned(),
            signal_ts_ms: 1_600_000,
            window_start_ms: 1_600_000,
            target_ts_ms: 2_200_000,
            window_open_price: 100.0,
            signal_price: 100.0,
            monte_carlo: estimate,
            final_probability: Some(FinalProbabilityEstimateV1 {
                raw_up: 0.57,
                final_up: 0.3051,
                final_down: 0.6949,
                status: ProbabilityCalibrationStatusV1::EmpiricallyCalibrated,
                simulation_version: crate::crowd_entry::monte_carlo::MONTE_CARLO_VERSION.to_owned(),
                calibration_version: Some("crowd_entry_probability_calibration.v1".to_owned()),
                eligible_settlement_count: 80,
            }),
        };
        let settlement_id = crate::settlement::SettlementId::new(
            crate::config::SettlementLane::CrowdEntryForecast,
            &payload.contract_id,
        )
        .unwrap();
        resolve_crowd_entry_monte_carlo_payload(
            &payload,
            &SettlementEvidence {
                settlement_id,
                aggregate_trade_id: 7,
                source: "binance_agg_trade".to_owned(),
                target_ts_ms: 2_200_000,
                actual_ts_ms: 2_200_001,
                price: settlement_price,
                lag_ms: 1,
                timely,
                aggressive_buy: Some(true),
                high_price: Some(103.0),
                high_ts_ms: Some(1_700_000),
                low_price: Some(99.0),
                low_ts_ms: Some(1_650_000),
            },
        )
        .unwrap()
    }

    #[test]
    fn restored_freeze_card_explains_recovered_pending_signal() {
        let estimate = MonteCarloEstimateV1::ready(
            77,
            20_000,
            64_787.20,
            64_787.20,
            0.0,
            1.0,
            0.0,
            0.578,
            0.422,
            0.55,
            0.61,
            MonteCarloParameterSnapshotV1::default(),
        )
        .unwrap();
        let payload = CrowdEntryMonteCarloSettlementPayload {
            horizon_protocol: crate::crowd_entry::horizon::SIGNAL_RELATIVE_HORIZON_PROTOCOL
                .to_owned(),
            contract_id: "crowd-entry-signal-10m:v1:1420000:2020000".to_owned(),
            forecast_id: "crowd-entry-contract-v3:1420000:2020000".to_owned(),
            signal_ts_ms: 1_420_000,
            window_start_ms: 1_420_000,
            target_ts_ms: 2_020_000,
            window_open_price: 64_787.20,
            signal_price: 64_787.20,
            monte_carlo: estimate,
            final_probability: Some(FinalProbabilityEstimateV1 {
                raw_up: 0.578,
                final_up: 0.578,
                final_down: 0.422,
                status: ProbabilityCalibrationStatusV1::Structural,
                simulation_version: crate::crowd_entry::monte_carlo::MONTE_CARLO_VERSION.to_owned(),
                calibration_version: None,
                eligible_settlement_count: 8,
            }),
        };

        let card = super::format_restored_freeze_card("BTCUSDT", &payload, 1_600_000)
            .expect("unexpired restored payload should be displayed");

        assert!(card.contains("[恢复冻结] BTCUSDT"), "{card}");
        assert!(
            card.contains("冻结预测       UP 57.8% / DOWN 42.2%"),
            "{card}"
        );
        assert!(card.contains("当前主方向     UP 57.8%"), "{card}");
        assert!(
            card.contains("概率状态       结构概率 · 尚未经验校准"),
            "{card}"
        );
        assert!(card.contains("有效结算       8 · 当前不足以校准"), "{card}");
        assert!(card.contains("触发价格       64787.20"), "{card}");
        assert!(card.contains("剩余420秒"), "{card}");
        assert!(
            card.contains("恢复原因       程序重启 · 延续原冻结信号 · 不重新计算"),
            "{card}"
        );
    }

    #[test]
    fn monte_carlo_settlement_card_makes_a_down_hit_auditable() {
        let result = monte_carlo_settlement_result(99.0, true);

        let card = super::format_monte_carlo_settlement_line(&result);

        assert!(card.contains("[结算：命中]"), "{card}");
        assert!(card.contains("预测 DOWN 69.5% · 实际 DOWN"), "{card}");
        assert!(
            card.contains("价格 100.00 → 结算价 99.00（-1.00 / -100.00 bps）"),
            "{card}"
        );
        assert!(card.contains("概率评分 Brier 0.0931（越低越好）"), "{card}");
        assert_eq!(card.lines().count(), 4, "{card}");
        assert!(!card.contains("最终 UP"), "{card}");
        assert!(!card.contains("概率误差"), "{card}");
    }

    #[test]
    fn monte_carlo_settlement_card_marks_a_wrong_direction_as_failed() {
        let result = monte_carlo_settlement_result(101.0, true);

        let card = super::format_monte_carlo_settlement_line(&result);

        assert!(card.contains("[结算：失败]"), "{card}");
        assert!(card.contains("预测 DOWN 69.5% · 实际 UP"), "{card}");
    }

    #[test]
    fn monte_carlo_settlement_card_labels_non_evaluable_results() {
        let mut flat = monte_carlo_settlement_result(100.0, true);
        flat.event_direction = Some("flat".to_owned());
        flat.up_probability_squared_error = None;
        let flat_card = super::format_monte_carlo_settlement_line(&flat);
        assert!(flat_card.contains("[结算：持平 · 不计输赢]"), "{flat_card}");

        let mut missing_probability = monte_carlo_settlement_result(99.0, true);
        missing_probability.final_probability = None;
        missing_probability.monte_carlo.p_up = None;
        missing_probability.monte_carlo.p_down = None;
        missing_probability.up_probability_squared_error = None;
        let missing_card = super::format_monte_carlo_settlement_line(&missing_probability);
        assert!(missing_card.contains("[结算：不可评价]"), "{missing_card}");
        assert!(
            missing_card.contains("预测 不可用 · 实际 DOWN"),
            "{missing_card}"
        );

        let late = monte_carlo_settlement_result(99.0, false);
        let late_line = super::format_monte_carlo_settlement_line(&late);
        assert!(late_line.contains("样本无效，不计概率"), "{late_line}");
    }

    #[test]
    fn crowd_path_settlement_card_reports_directional_failure_without_path_research() {
        let mut estimate = MonteCarloEstimateV1::ready(
            77,
            20_000,
            64_941.80,
            64_941.80,
            0.0,
            1.0,
            0.0,
            0.4264,
            0.5736,
            0.392,
            0.444,
            MonteCarloParameterSnapshotV1::default(),
        )
        .unwrap();
        let mut counts = CrowdPathCounts::default();
        for _ in 0..6 {
            counts.record(CrowdPathOutcome::SweepReverse, true, true, true);
        }
        for _ in 0..2 {
            counts.record(CrowdPathOutcome::Follow, true, true, false);
        }
        counts.record(CrowdPathOutcome::AbsorbReverse, true, true, false);
        counts.record(CrowdPathOutcome::DirectOpposite, true, true, false);
        estimate.crowd_path = Some(
            counts
                .into_estimate(
                    ForecastDirection::Short,
                    ZoneBand::normalized(64_955.0, 10.0).unwrap(),
                    ZoneBand::normalized(65_020.0, 10.0).unwrap(),
                )
                .unwrap(),
        );
        let payload = CrowdEntryMonteCarloSettlementPayload {
            horizon_protocol: crate::crowd_entry::horizon::SIGNAL_RELATIVE_HORIZON_PROTOCOL
                .to_owned(),
            contract_id: "crowd-entry-signal-10m:v1:1600000:2200000".to_owned(),
            forecast_id: "crowd-entry-contract-v3:1600000:2200000".to_owned(),
            signal_ts_ms: 1_600_000,
            window_start_ms: 1_600_000,
            target_ts_ms: 2_200_000,
            window_open_price: 64_941.80,
            signal_price: 64_941.80,
            monte_carlo: estimate,
            final_probability: None,
        };
        let result = resolve_crowd_entry_monte_carlo_payload(
            &payload,
            &SettlementEvidence {
                settlement_id: crate::settlement::SettlementId::new(
                    crate::config::SettlementLane::CrowdEntryForecast,
                    &payload.contract_id,
                )
                .unwrap(),
                aggregate_trade_id: 8,
                source: "binance_agg_trade".to_owned(),
                target_ts_ms: 2_200_000,
                actual_ts_ms: 2_200_554,
                price: 64_945.20,
                lag_ms: 554,
                timely: true,
                aggressive_buy: Some(true),
                high_price: Some(64_945.20),
                high_ts_ms: Some(1_700_000),
                low_price: Some(64_940.00),
                low_ts_ms: Some(1_650_000),
            },
        )
        .unwrap();

        let card = super::format_crowd_path_settlement_card(&result, 0.57).unwrap();

        assert!(card.contains("[固定结算]"));
        assert!(card.contains("建议方向       DOWN"));
        assert!(card.contains("实际方向       UP"));
        assert!(card.contains("预测结果       失败"));
        assert!(card.contains("触发64941.80 · 结算64945.20"));
        assert!(card.contains("价格变化       +3.40 USDT · +0.52 bps"));
        assert!(card.contains("结算取价       延迟554ms · first-post-boundary-agg-trade.v1"));
        for research_field in [
            "真实路径",
            "二维结算",
            "冻结顺势路径",
            "冻结反向路径",
            "结果核对",
        ] {
            assert!(!card.contains(research_field));
        }
        assert_eq!(card.matches("┌─").count(), 1);
    }
}
