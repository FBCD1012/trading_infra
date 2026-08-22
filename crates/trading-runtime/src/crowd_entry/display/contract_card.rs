use super::*;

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

pub(super) fn crowd_direction_probability_line(estimate: &MonteCarloEstimateV1) -> Option<String> {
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

pub(super) const fn forecast_direction_label(direction: ForecastDirection) -> &'static str {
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

pub(super) fn joint_mechanism_line(
    label: &str,
    overall: f64,
    within_relation: Option<f64>,
) -> String {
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

pub(super) fn finite_price(price: f64) -> String {
    if price.is_finite() && price > 0.0 {
        format!("{price:.2}")
    } else {
        "不可用".to_owned()
    }
}
