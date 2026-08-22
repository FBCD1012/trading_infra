pub fn classify_paper_loss(
    outcome: &str,
    return_bps: f64,
    mfe_bps: f64,
    _mae_bps: f64,
    kline_position_in_range: Option<f64>,
    data_health: &str,
    liquidity_blockers: &str,
    liquidity_summary: &str,
) -> String {
    if outcome != "LOSS" && return_bps >= 0.0 {
        return "-".to_string();
    }
    let health = data_health.to_ascii_lowercase();
    if health.contains("stale") || health.contains("过期") {
        return "数据不健康".to_string();
    }
    let blockers = liquidity_blockers.to_ascii_lowercase();
    let summary = liquidity_summary.to_ascii_lowercase();
    if blockers.contains("counter")
        || blockers.contains("cvd")
        || blockers.contains("depth")
        || summary.contains("cvd=up")
        || summary.contains("depth=buy")
    {
        return "盘口背离".to_string();
    }
    if mfe_bps > 0.0 {
        return "反抽".to_string();
    }
    if liquidity_summary.contains("价值区下方")
        || liquidity_summary.contains("价值区上方")
        || liquidity_summary.contains("VP空间不足")
    {
        return "VP空间不足".to_string();
    }
    if kline_position_in_range.is_some_and(|position| !(0.0..=1.0).contains(&position)) {
        return "追尾".to_string();
    }
    "方向错误".to_string()
}
