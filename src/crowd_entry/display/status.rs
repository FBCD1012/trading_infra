use super::*;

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
